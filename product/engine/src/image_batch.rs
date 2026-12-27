use crate::{EngineError, Result};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;
use ureq::ResponseExt;
use url::{Origin, Url};
use voxvulgi_kernel::fetch::{FetchFailure, FetchPort, FetchStop, PageContent, PageLink, PagePicture, RequestKind, SkipReason, StopReason};

#[cfg(test)]
#[path = "image_batch_tracking_tests.rs"]
mod tracking_tests;

const DEFAULT_MAX_PAGES: usize = 1500;
const MAX_MAX_PAGES: usize = 5000;
const DEFAULT_DELAY_MS: u64 = 350;
const MAX_DELAY_MS: u64 = 10_000;
const DEFAULT_OUTPUT_SUBDIR: &str = "image_archive";
const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
const MAX_INLINE_RESOLVE_PAGES: usize = 24;
const MAX_INLINE_HTML_BYTES: u64 = 2 * 1024 * 1024;

const PROFILE_MARKERS: &[&str] = &[
    "avatar",
    "profile",
    "userpic",
    "gravatar",
    "author-photo",
    "member-photo",
    "display-picture",
];

const NOISE_IMAGE_MARKERS: &[&str] = &[
    "emoji",
    "emoticon",
    "smiley",
    "icon",
    "sprite",
    "logo",
    "badge",
    "reaction",
    "sticker",
    "rank",
    "spacer",
    "placeholder",
];

const THUMB_HINTS: &[&str] = &[
    "thumb",
    "thumbnail",
    "_tn",
    "-tn",
    "_sm",
    "-sm",
    "_small",
    "-small",
    "small/",
    "/small",
];

const THUMB_ATTR_MARKERS: &[&str] = &["thumb", "thumbnail", "preview", "mini", "small"];

const NEXT_TEXT_MARKERS: &[&str] = &[
    "next", "older", "more", "weiter", "suivant", "volgende", "nast", "\u{203A}", "\u{00BB}", ">>",
    ">",
];

const IMAGE_ATTRS: &[&str] = &[
    "src",
    "data-src",
    "data-original",
    "data-full",
    "data-lazy-src",
];

const ANCHOR_IMAGE_ATTRS: &[&str] = &[
    "href",
    "data-src",
    "data-original",
    "data-full",
    "data-image",
    "data-url",
    "data-lightbox",
    "data-photo",
];

const URL_QUERY_THUMB_KEYS: &[&str] = &[
    "w",
    "h",
    "width",
    "height",
    "size",
    "thumb",
    "thumbnail",
    "fit",
    "crop",
    "quality",
    "resize",
    "maxwidth",
    "maxheight",
    "sz",
    "s",
];

const IFRAME_CONTENT_HINTS: &[&str] = &[
    "/embed/",
    "/iframe/",
    "/attachment/",
    "/attachments/",
    "/gallery/",
    "/photo/",
    "/photos/",
    "/image/",
    "/images/",
    "/media/",
    "image=",
    "photo=",
    "media=",
    "attachment=",
    "file=",
];

const IMAGE_EXTS: &[&str] = &[
    ".jpg", ".jpeg", ".png", ".gif", ".webp", ".bmp", ".tif", ".tiff", ".svg", ".avif", ".heic",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageBatchRequest {
    pub start_urls: Vec<String>,
    pub max_pages: usize,
    pub delay_ms: u64,
    pub allow_cross_domain: bool,
    pub follow_content_links: bool,
    pub skip_url_keywords: Vec<String>,
    pub output_subdir: String,
    pub auth_cookie: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageBatchSummary {
    pub pages_crawled: usize,
    pub images_downloaded: usize,
    pub skipped_profile_images: usize,
    pub duplicate_images: usize,
    pub failed_images: usize,
    #[serde(default)]
    pub failure_reasons: BTreeMap<String, usize>,
    #[serde(default)]
    pub page_failure_reasons: BTreeMap<String, usize>,
    #[serde(default)]
    pub suppressed_images: usize,
    pub manifest_path: String,
    pub output_dir: String,
    /// WP-0367: the stop word and sentence of a stopped Sourcebook job; absent for every other job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_sentence: Option<String>,
}

#[derive(Debug, Clone)]
struct ImageCandidate {
    page_url: String,
    urls: Vec<String>,
    skip_profile: bool,
}

#[derive(Debug, Clone)]
enum CandidateStatus {
    Downloaded,
    Duplicate,
    SkippedProfile,
    SkippedCustomKeyword,
    Failed(&'static str),
    Retryable { url: String, reason: &'static str },
    SkippedDeleted,
    Stopped(FetchStop),
}

#[derive(Debug, Clone)]
pub struct ImageMemberRetry {
    pub key: String,
    pub page_url: String,
    pub urls: Vec<String>,
    pub verified_url: String,
    pub number: u8,
    pub not_before_ms: i64,
    pub reason: String,
}

const IMAGE_RETRY_LIMIT: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageAdmission {
    Acquire,
    Existing,
    Deleted,
}

/// WP-0367: what the capture port did with the chosen picture of a Sourcebook job.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureOutcome {
    Stored { path: std::path::PathBuf },
    SecondFind,
    Skipped { reason: SkipReason, sentence: String },
    Stop(FetchStop),
}

pub trait ImageAcquisition {
    fn request_origin(&self) -> Option<Origin> { None }
    fn admit_candidate(&mut self, page_url: &str, urls: &[String]) -> Result<ImageAdmission>;
    fn admit_variant(&mut self, url: &str) -> Result<ImageAdmission>;
    fn before_write(&mut self, url: &str) -> Result<()>;
    fn finalize(&mut self, page_url: &str, url: &str, urls: &[String], path: &Path) -> Result<()>;
    fn finalize_guarded(&mut self, page_url: &str, url: &str, urls: &[String], path: &Path, _guard: &crate::library::PhysicalOutputGuard) -> Result<()> {
        self.finalize(page_url, url, urls, path)
    }
    fn cleanup_failed_output(&self, _path: &Path) -> Result<bool> { Ok(true) }
    fn abort(&mut self) -> Result<()>;
    fn pending_retries(&self) -> Result<Vec<ImageMemberRetry>> { Ok(Vec::new()) }
    fn save_retry(&self, _retry: &ImageMemberRetry) -> Result<()> { Ok(()) }
    fn show_retry(&self, _retry: &ImageMemberRetry) -> Result<()> { Ok(()) }
    fn finish_retry(&self, _key: &str) -> Result<()> { Ok(()) }
    fn retry_allowed(&self) -> Result<bool> { Ok(true) }
    /// WP-0367: Some for a Sourcebook-owned job: job slot, every request through the port (no job agent, no cookie, no delay sleep, no <host>/images folder).
    fn fetch_port(&self) -> Option<std::sync::Arc<dyn voxvulgi_kernel::fetch::FetchPort>> { None }
    /// WP-0367: the id the port calls carry.
    fn job_key(&self) -> String { String::new() }
    /// WP-0367: after the slot is taken and before any request; Some(stop) ends the job with no request.
    fn fetch_job_start(&mut self) -> Result<Option<voxvulgi_kernel::fetch::FetchStop>> { Ok(None) }
    /// WP-0367: Some places, registers and records the chosen picture; None keeps today's name, write and finalize.
    fn capture_picture(&mut self, _page_url: &str, _picture_url: &str, _urls: &[String], _bytes: &[u8], _digest: &str, _ext: &str) -> Result<Option<CaptureOutcome>> { Ok(None) }
    /// WP-0367: once on the normal and the error exit of a job whose fetch_port is Some.
    fn fetch_job_end(&mut self, _stop: Option<&voxvulgi_kernel::fetch::FetchStop>) -> Result<()> { Ok(()) }
}

struct UntrackedImageAcquisition;

impl ImageAcquisition for UntrackedImageAcquisition {
    fn admit_candidate(&mut self, _: &str, _: &[String]) -> Result<ImageAdmission> { Ok(ImageAdmission::Acquire) }
    fn admit_variant(&mut self, _: &str) -> Result<ImageAdmission> { Ok(ImageAdmission::Acquire) }
    fn before_write(&mut self, _: &str) -> Result<()> { Ok(()) }
    fn finalize(&mut self, _: &str, _: &str, _: &[String], _: &Path) -> Result<()> { Ok(()) }
    fn abort(&mut self) -> Result<()> { Ok(()) }
}

pub fn build_image_batch_request(
    start_urls: Vec<String>,
    max_pages: Option<usize>,
    delay_ms: Option<u64>,
    allow_cross_domain: Option<bool>,
    follow_content_links: Option<bool>,
    skip_url_keywords: Vec<String>,
    output_subdir: Option<String>,
    auth_cookie: Option<String>,
) -> Result<ImageBatchRequest> {
    let start_urls = normalize_start_urls(start_urls)?;
    if start_urls.is_empty() {
        return Err(EngineError::InstallFailed(
            "provide at least one valid http(s) page URL".to_string(),
        ));
    }

    let max_pages = max_pages
        .unwrap_or(DEFAULT_MAX_PAGES)
        .clamp(1, MAX_MAX_PAGES);
    let delay_ms = delay_ms.unwrap_or(DEFAULT_DELAY_MS).min(MAX_DELAY_MS);
    let allow_cross_domain = allow_cross_domain.unwrap_or(false);
    let follow_content_links = follow_content_links.unwrap_or(false);
    let output_subdir = sanitize_output_subdir(output_subdir.as_deref().unwrap_or(""));
    let skip_url_keywords = normalize_keywords(skip_url_keywords);
    let auth_cookie = normalize_cookie(auth_cookie.as_deref());

    Ok(ImageBatchRequest {
        start_urls,
        max_pages,
        delay_ms,
        allow_cross_domain,
        follow_content_links,
        skip_url_keywords,
        output_subdir,
        auth_cookie,
    })
}

pub fn run_image_batch_download<FShouldCancel, FSetProgress, FLog>(
    request: &ImageBatchRequest,
    output_root: &Path,
    manifest_path: &Path,
    should_cancel: FShouldCancel,
    set_progress: FSetProgress,
    log_line: FLog,
) -> Result<ImageBatchSummary>
where
    FShouldCancel: FnMut() -> Result<bool>,
    FSetProgress: FnMut(f32) -> Result<()>,
    FLog: FnMut(&str, &str, serde_json::Value) -> Result<()>,
{
    run_image_batch_download_tracked(request, output_root, manifest_path, should_cancel,
        set_progress, log_line, &mut UntrackedImageAcquisition)
}

pub fn run_image_batch_download_tracked<FShouldCancel, FSetProgress, FLog>(
    request: &ImageBatchRequest,
    output_root: &Path,
    manifest_path: &Path,
    should_cancel: FShouldCancel,
    set_progress: FSetProgress,
    log_line: FLog,
    acquisition: &mut impl ImageAcquisition,
) -> Result<ImageBatchSummary>
where
    FShouldCancel: FnMut() -> Result<bool>,
    FSetProgress: FnMut(f32) -> Result<()>,
    FLog: FnMut(&str, &str, serde_json::Value) -> Result<()>,
{
    let mut summary = ImageBatchSummary {
        pages_crawled: 0, images_downloaded: 0, skipped_profile_images: 0, duplicate_images: 0, failed_images: 0,
        failure_reasons: BTreeMap::new(), page_failure_reasons: BTreeMap::new(), suppressed_images: 0,
        manifest_path: manifest_path.to_string_lossy().to_string(), output_dir: output_root.to_string_lossy().to_string(),
        end_reason: None, end_sentence: None,
    };
    let Some(port) = acquisition.fetch_port() else {
        crawl(request, output_root, manifest_path, should_cancel, set_progress, log_line, acquisition, &mut summary, None)?;
        return Ok(summary);
    };
    // WP-0367: a Sourcebook-owned job: the job slot, every request through the port, a stop as end reason.
    let asked = std::cell::RefCell::new(should_cancel);
    let ask = || (*asked.borrow_mut())();
    let cancel = || !matches!(ask(), Ok(false));
    let host = request.start_urls.first().map(|url| fetch_host(url)).unwrap_or_default();
    let mut fetch = Fetching { port, key: acquisition.job_key(), cancel: &cancel, host, first_page: true, started: false, stop: None };
    let crawled = crawl(request, output_root, manifest_path, ask, set_progress, log_line, acquisition, &mut summary, Some(&mut fetch));
    fetch.finish(crawled, acquisition, summary)
}

const START_PAGE_UNREADABLE: &str = "The site's start page held nothing VoxVulgi could read; it was not counted as empty.";

/// WP-0367: the port side of a Sourcebook-owned crawl. Dropped after a taken job slot, it calls
/// `FetchPort::job_end` once with the last stop, on every exit, an unwinding panic included.
struct Fetching<'a> {
    port: std::sync::Arc<dyn FetchPort>,
    key: String,
    cancel: &'a dyn Fn() -> bool,
    host: String,
    first_page: bool,
    started: bool,
    stop: Option<FetchStop>,
}

impl Fetching<'_> {
    fn stop_with(&self, reason: StopReason, sentence: String) -> FetchStop {
        FetchStop { reason, host: self.host.clone(), wake_at_ms: None, rule: None, sentence }
    }

    fn failed(&self, error: &EngineError) -> FetchStop {
        let sentence = match error { EngineError::InstallFailed(text) => text.clone(), other => other.to_string() };
        self.stop_with(StopReason::Failed, sentence)
    }

    /// The job slot, then the acquisition's own check; false when the job stops before any request.
    fn begin(&mut self, acquisition: &mut impl ImageAcquisition) -> Result<bool> {
        match self.port.job_start(&self.key, self.cancel) {
            Err(_) if (self.cancel)() => return Err(EngineError::JobInterruptedByShutdown),
            Err(FetchFailure::Stop(stop)) => self.stop = Some(stop),
            Err(FetchFailure::Skip { sentence, .. }) => self.stop = Some(self.stop_with(StopReason::Failed, sentence)),
            Ok(()) => {
                self.started = true;
                self.stop = acquisition.fetch_job_start().unwrap_or_else(|error| Some(self.failed(&error)));
            }
        }
        if let Some(stop) = self.stop.as_mut().filter(|stop| stop.host.is_empty()) {
            stop.host = self.host.clone();
        }
        Ok(self.stop.is_none())
    }

    /// A page that is no readable HTML page: the start page is the stop blocked, so no Sourcebook
    /// job ends with no page and a page reason (recheck 2 R2-1); a later page counts its reason.
    fn page_refused(&mut self, counted: &str, first: bool, reasons: &mut BTreeMap<String, usize>) -> bool {
        if first {
            self.stop = Some(self.stop_with(StopReason::Blocked, START_PAGE_UNREADABLE.into()));
        } else {
            *reasons.entry(counted.into()).or_insert(0) += 1;
        }
        first
    }

    /// A refusal of the port for a page; true ends the crawl.
    fn page_failed(&mut self, failure: FetchFailure, first: bool, reasons: &mut BTreeMap<String, usize>) -> bool {
        match failure {
            FetchFailure::Stop(stop) => self.stop = Some(stop),
            FetchFailure::Skip { reason, .. } => return self.page_refused(reason.word(), first, reasons),
        }
        true
    }

    /// The end: a cancel stays a cancel; any other crawl error is the stop failed (recheck N1 (a));
    /// the acquisition's job end; the stop becomes the summary's end reason.
    fn finish(mut self, crawled: Result<()>, acquisition: &mut impl ImageAcquisition, mut summary: ImageBatchSummary) -> Result<ImageBatchSummary> {
        let canceled = match crawled {
            Err(EngineError::JobInterruptedByShutdown) => true,
            Err(error) => {
                self.stop = Some(self.stop.take().unwrap_or_else(|| self.failed(&error)));
                false
            }
            Ok(()) => self.stop.is_some() && (self.cancel)(),
        };
        if canceled {
            self.stop = None;
            let _ = acquisition.fetch_job_end(None);
            return Err(EngineError::JobInterruptedByShutdown);
        }
        if let Err(error) = acquisition.fetch_job_end(self.stop.as_ref()) {
            self.stop = Some(self.stop.take().unwrap_or_else(|| self.failed(&error)));
        }
        if let Some(stop) = &self.stop {
            (summary.end_reason, summary.end_sentence) = (Some(stop.reason.word().to_owned()), Some(stop.sentence.clone()));
        }
        Ok(summary)
    }
}

impl Drop for Fetching<'_> {
    fn drop(&mut self) {
        if self.started {
            self.port.job_end(&self.key, self.stop.as_ref());
        }
    }
}

/// WP-0367: a host as the Sourcebook ports name it: lowercase, no trailing dot, a port that is
/// not the scheme's default.
fn fetch_host(raw: &str) -> String {
    Url::parse(raw).ok().and_then(|url| {
        let host = url.host_str()?.to_ascii_lowercase();
        let host = host.strip_suffix('.').unwrap_or(&host).to_owned();
        Some(url.port().map_or_else(|| host.clone(), |port| format!("{host}:{port}")))
    }).unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn crawl<FShouldCancel, FSetProgress, FLog>(
    request: &ImageBatchRequest,
    output_root: &Path,
    manifest_path: &Path,
    mut should_cancel: FShouldCancel,
    mut set_progress: FSetProgress,
    mut log_line: FLog,
    acquisition: &mut impl ImageAcquisition,
    summary: &mut ImageBatchSummary,
    mut fetch: Option<&mut Fetching<'_>>,
) -> Result<()>
where
    FShouldCancel: FnMut() -> Result<bool>,
    FSetProgress: FnMut(f32) -> Result<()>,
    FLog: FnMut(&str, &str, serde_json::Value) -> Result<()>,
{
    std::fs::create_dir_all(output_root)?;
    if let Some(parent) = manifest_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let manifest_file = std::fs::File::create(manifest_path)?;
    let mut manifest = std::io::BufWriter::new(manifest_file);
    write_manifest_header(&mut manifest)?;

    let mut config = ureq::Agent::config_builder();
    config = config
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent(DEFAULT_USER_AGENT);
    let network_origin = acquisition.request_origin();
    if network_origin.is_some() {
        config = config.proxy(None).max_redirects(0);
    }
    let agent: ureq::Agent = config.build().into();
    if let Some(fetch) = fetch.as_deref_mut() {
        if !fetch.begin(acquisition)? {
            manifest.flush()?;
            return Ok(());
        }
    }

    let allowed_hosts: HashSet<String> = request
        .start_urls
        .iter()
        .filter_map(|url| host_of(url))
        .collect();

    let mut queue: VecDeque<String> = request.start_urls.iter().cloned().collect();
    let mut visited_pages: HashSet<String> = HashSet::new();
    let mut seen_image_urls: HashSet<String> = HashSet::new();
    let mut seen_hashes: HashSet<String> = HashSet::new();
    let mut pending_retries = VecDeque::from(acquisition.pending_retries()?);
    if pending_retries.iter().any(|retry| {
        !allows_image_request(network_origin.as_ref(), &retry.page_url)
            || !allows_image_request(network_origin.as_ref(), &retry.verified_url)
    }) {
        return Err(EngineError::InstallFailed("Image retry is outside the owned fixture origin".into()));
    }
    seen_image_urls.extend(pending_retries.iter().map(|retry| retry.key.clone()));
    // WP-0367: the port answers whole bodies, so a Sourcebook crawl has no member retry.
    if fetch.is_some() { pending_retries.clear(); }

    // The counts live in the summary, so a Sourcebook job keeps them when its crawl fails.
    let ImageBatchSummary {
        pages_crawled, images_downloaded: downloaded, skipped_profile_images: skipped_profile, duplicate_images,
        failed_images, failure_reasons, page_failure_reasons, suppressed_images, ..
    } = summary;

    while let Some(page_url) = queue.pop_front() {
        if *pages_crawled >= request.max_pages {
            break;
        }

        if should_cancel()? {
            break;
        }

        if !visited_pages.insert(page_url.clone()) {
            continue;
        }

        if !allows_image_request(network_origin.as_ref(), &page_url) {
            *page_failure_reasons.entry("Image source is outside the owned fixture origin".into()).or_insert(0) += 1;
            continue;
        }
        if !request.allow_cross_domain {
            let Some(host) = host_of(&page_url) else {
                continue;
            };
            if !allowed_hosts.contains(&host) {
                continue;
            }
        }

        let (html_buf, first, widget) = if let Some(fetch) = fetch.as_deref_mut() {
            // WP-0367: the page through the port.
            let first = std::mem::replace(&mut fetch.first_page, false);
            match fetch.port.get(&fetch.key, &page_url, RequestKind::Page, fetch.cancel) {
                Ok(reply) if (200..300).contains(&reply.status) && is_html_content_type(&reply.content_type.to_ascii_lowercase()) =>
                    (reply.body, first, reply.widget_marker),
                Ok(reply) => {
                    let counted = if (200..300).contains(&reply.status) { "Source URL did not return a supported image page" }
                        else { image_http_failure(reply.status) };
                    if fetch.page_refused(counted, first, page_failure_reasons) { break; }
                    continue;
                }
                Err(failure) => {
                    if fetch.page_failed(failure, first, page_failure_reasons) { break; }
                    continue;
                }
            }
        } else {
            let mut response =
                match call_get_with_cookie(&agent, &page_url, request.auth_cookie.as_deref()) {
                    Ok(resp) => resp,
                    Err(err) => {
                        *page_failure_reasons.entry("Could not connect to the image source page".into()).or_insert(0) += 1;
                        log_line(
                            "warn",
                            "image_batch_page_fetch_failed",
                            serde_json::json!({
                                "url": redact_url_for_log(&page_url),
                                "error": err.to_string()
                            }),
                        )?;
                        continue;
                    }
                };

            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                *page_failure_reasons.entry(image_http_failure(status).into()).or_insert(0) += 1;
                continue;
            }

            let content_type = header_string(&response, "content-type");
            if !is_html_content_type(&content_type) {
                *page_failure_reasons.entry("Source URL did not return a supported image page".into()).or_insert(0) += 1;
                continue;
            }

            let mut html_buf = Vec::new();
            if response
                .body_mut()
                .as_reader()
                .read_to_end(&mut html_buf)
                .is_err()
            {
                *page_failure_reasons.entry("Source page transfer did not complete".into()).or_insert(0) += 1;
                continue;
            }
            (html_buf, false, false)
        };

        *pages_crawled += 1;
        let pct = 0.10 + 0.80 * ((*pages_crawled as f32) / (request.max_pages as f32)).min(1.0);
        set_progress(pct)?;
        let html = String::from_utf8_lossy(&html_buf).into_owned();
        let document = Html::parse_document(&html);

        log_line(
            "info",
            "image_batch_page_crawled",
            serde_json::json!({
                "index": pages_crawled,
                "url": redact_url_for_log(&page_url),
            }),
        )?;

        let candidates = extract_image_candidates(&document, &page_url);
        if let Some(fetch) = fetch.as_deref_mut() {
            let (next, content) = discover_links(&document, &page_url, request.follow_content_links);
            let links = next.len() + content.len();
            if let Err(failure) = fetch.port.page_seen(&fetch.key, &page_url, candidates.len(), links, first, widget) {
                if fetch.page_failed(failure, first, page_failure_reasons) { break; }
                continue;
            }
        }
        for mut candidate in candidates {
            if should_cancel()? {
                break;
            }
            if network_origin.is_some() {
                candidate.urls.retain(|url| allows_image_request(network_origin.as_ref(), url));
                if candidate.urls.is_empty() {
                    *failed_images += 1;
                    *failure_reasons.entry("Image URL is outside the owned fixture origin".into()).or_insert(0) += 1;
                    continue;
                }
            }
            let Some(first_url) = candidate.urls.first() else {
                continue;
            };
            if !seen_image_urls.insert(first_url.clone()) {
                continue;
            }

            let host_folder = sanitize_name(
                host_of(&candidate.page_url)
                    .as_deref()
                    .unwrap_or("unknown-host"),
            );
            let image_out_dir = output_root.join(host_folder).join("images");
            // WP-0367: a Sourcebook crawl makes no <host>/images folder; the capture port names the file.
            let image_out_dir = if fetch.is_some() { output_root.to_path_buf() } else { image_out_dir };
            if fetch.is_none() { std::fs::create_dir_all(&image_out_dir)?; }

            let result = download_candidate_image(
                &agent,
                &candidate,
                &image_out_dir,
                &mut seen_hashes,
                &request.skip_url_keywords,
                request.auth_cookie.as_deref(),
                acquisition,
                None,
            );
            let released = acquisition.abort();
            let (status, saved_path, byte_count, digest) = match (result, released) {
                (Ok(result), Ok(())) => result,
                (Err(error), Ok(())) | (Ok(_), Err(error)) => return Err(error),
                (Err(error), Err(release_error)) => return Err(EngineError::InstallFailed(format!(
                    "{error}; image claim release also failed: {release_error}"
                ))),
            };

            match &status {
                CandidateStatus::Downloaded => *downloaded += 1,
                CandidateStatus::Duplicate => *duplicate_images += 1,
                CandidateStatus::SkippedProfile => *skipped_profile += 1,
                CandidateStatus::SkippedCustomKeyword => {}
                CandidateStatus::Failed(reason) => {
                    *failed_images += 1;
                    *failure_reasons.entry((*reason).to_string()).or_insert(0) += 1;
                }
                CandidateStatus::Retryable { url, reason } => {
                    let retry = ImageMemberRetry {
                        key: first_url.clone(),
                        page_url: candidate.page_url.clone(),
                        urls: candidate.urls.clone(),
                        verified_url: url.clone(),
                        number: 1,
                        not_before_ms: retry_clock_ms().saturating_add(30_000),
                        reason: (*reason).to_string(),
                    };
                    acquisition.save_retry(&retry)?;
                    pending_retries.push_back(retry);
                }
                CandidateStatus::SkippedDeleted => *suppressed_images += 1,
                CandidateStatus::Stopped(stop) => if let Some(fetch) = fetch.as_deref_mut() { fetch.stop = Some(stop.clone()); },
            }

            write_manifest_row(
                &mut manifest,
                &[
                    &candidate.page_url,
                    first_url,
                    status_as_str(&status),
                    saved_path.as_deref().unwrap_or(""),
                    &byte_count.map(|v| v.to_string()).unwrap_or_default(),
                    digest.as_deref().unwrap_or(""),
                    &candidate.urls.len().to_string(),
                    candidate_reason(&status),
                ],
            )?;
            if fetch.as_ref().is_some_and(|fetch| fetch.stop.is_some()) { break; }
        }
        if fetch.as_ref().is_some_and(|fetch| fetch.stop.is_some()) { break; }

        let (next_links, content_links) =
            discover_links(&document, &page_url, request.follow_content_links);
        for link in next_links.into_iter().chain(content_links.into_iter()) {
            if visited_pages.contains(&link) || !allows_image_request(network_origin.as_ref(), &link) {
                continue;
            }
            if !request.allow_cross_domain {
                let Some(host) = host_of(&link) else {
                    continue;
                };
                if !allowed_hosts.contains(&host) {
                    continue;
                }
            }
            queue.push_back(link);
        }

        if request.delay_ms > 0 && fetch.is_none() {
            thread::sleep(Duration::from_millis(request.delay_ms));
        }
    }

    while let Some(mut retry) = pending_retries.pop_front() {
        if should_cancel()? { break; }
        acquisition.show_retry(&retry)?;
        loop {
            if should_cancel()? { break; }
            let remaining = retry.not_before_ms.saturating_sub(retry_clock_ms());
            if remaining <= 0 && acquisition.retry_allowed()? { break; }
            thread::sleep(Duration::from_millis(if remaining > 0 { remaining.min(250) as u64 } else { 1000 }));
        }
        if should_cancel()? { break; }
        let mut retry_urls: Vec<_> = retry.urls.iter()
            .filter(|url| allows_image_request(network_origin.as_ref(), url))
            .cloned().collect();
        if network_origin.is_some() && retry_urls.is_empty() {
            retry_urls.push(retry.verified_url.clone());
        }
        let candidate = ImageCandidate {
            page_url: retry.page_url.clone(),
            urls: retry_urls,
            skip_profile: false,
        };
        let host_folder = sanitize_name(host_of(&candidate.page_url).as_deref().unwrap_or("unknown-host"));
        let output_dir = output_root.join(host_folder).join("images");
        std::fs::create_dir_all(&output_dir)?;
        let result = download_candidate_image(
            &agent, &candidate, &output_dir, &mut seen_hashes, &request.skip_url_keywords,
            request.auth_cookie.as_deref(), acquisition, Some(&retry.verified_url),
        );
        acquisition.abort()?;
        let (mut status, saved, bytes, digest) = result?;
        if let CandidateStatus::Retryable { reason, .. } = &status {
            if retry.number < IMAGE_RETRY_LIMIT {
                retry.number += 1;
                retry.not_before_ms = retry_clock_ms().saturating_add(120_000);
                retry.reason = (*reason).to_string();
                acquisition.save_retry(&retry)?;
            } else {
                status = CandidateStatus::Failed("Image transfer failed after two automatic retries");
            }
        }
        let scheduled = matches!(&status, CandidateStatus::Retryable { .. });
        write_manifest_row(&mut manifest, &[
            &candidate.page_url, &retry.verified_url, status_as_str(&status),
            saved.as_deref().unwrap_or(""), &bytes.map(|v| v.to_string()).unwrap_or_default(),
            digest.as_deref().unwrap_or(""), &candidate.urls.len().to_string(), candidate_reason(&status),
        ])?;
        manifest.flush()?;
        if scheduled {
            pending_retries.push_back(retry);
            continue;
        }
        acquisition.finish_retry(&retry.key)?;
        match status {
            CandidateStatus::Downloaded => *downloaded += 1,
            CandidateStatus::Duplicate => *duplicate_images += 1,
            CandidateStatus::SkippedDeleted => *suppressed_images += 1,
            CandidateStatus::Failed(reason) => {
                *failed_images += 1;
                *failure_reasons.entry(reason.to_string()).or_insert(0) += 1;
            }
            _ => {}
        }
    }
    manifest.flush()?;
    Ok(())
}

fn retry_clock_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or_default()
}

fn normalize_start_urls(inputs: Vec<String>) -> Result<Vec<String>> {
    let mut output: Vec<String> = Vec::new();
    for input in inputs {
        for part in input.split(|ch| matches!(ch, '\n' | '\r' | '\t' | ',' | ';' | ' ')) {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let normalized = normalize_http_url(trimmed)?;
            if !output.iter().any(|existing| existing == &normalized) {
                output.push(normalized);
            }
        }
    }
    Ok(output)
}

fn normalize_http_url(value: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed("empty URL provided".to_string()));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| EngineError::InstallFailed("invalid URL format".to_string()))?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => {
            return Err(EngineError::InstallFailed(format!(
                "unsupported URL scheme for {}; only http/https are allowed",
                redact_url_for_log(trimmed)
            )));
        }
    }
    if parsed.host_str().is_none() {
        return Err(EngineError::InstallFailed(format!(
            "URL is missing host: {}",
            redact_url_for_log(trimmed)
        )));
    }
    Ok(trimmed.to_string())
}

fn sanitize_output_subdir(value: &str) -> String {
    let safe = sanitize_name(value);
    if safe.is_empty() {
        DEFAULT_OUTPUT_SUBDIR.to_string()
    } else {
        safe
    }
}

fn normalize_keywords(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in values {
        for part in raw.split(|ch| matches!(ch, '\n' | '\r' | '\t' | ',' | ';' | ' ')) {
            let trimmed = part.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                continue;
            }
            if !out.iter().any(|existing| existing == &trimmed) {
                out.push(trimmed);
            }
        }
    }
    out
}

fn normalize_cookie(value: Option<&str>) -> Option<String> {
    let raw = value.unwrap_or("").trim();
    if raw.is_empty() {
        return None;
    }

    if let Some(from_json) = cookie_json_to_header(raw) {
        return Some(from_json);
    }

    let path = Path::new(raw);
    if path.exists() && path.is_file() {
        if let Ok(contents) = std::fs::read_to_string(path) {
            if let Some(from_json) = cookie_json_to_header(&contents) {
                return Some(from_json);
            }

            let trimmed = contents.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    Some(raw.to_string())
}

fn cookie_json_to_header(raw_json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(raw_json).ok()?;
    let mut pairs: Vec<(String, String)> = Vec::new();

    fn push_pair(pairs: &mut Vec<(String, String)>, name: &str, value: &str) {
        let name = name.trim();
        if name.is_empty() || name.contains(';') || name.contains('=') {
            return;
        }
        pairs.push((name.to_string(), value.trim().to_string()));
    }

    fn collect_from_value(value: &serde_json::Value, pairs: &mut Vec<(String, String)>) {
        match value {
            serde_json::Value::Array(values) => {
                for item in values {
                    collect_from_value(item, pairs);
                }
            }
            serde_json::Value::Object(map) => {
                if let (Some(name), Some(value)) = (map.get("name"), map.get("value")) {
                    if let (Some(name), Some(value)) = (name.as_str(), value.as_str()) {
                        push_pair(pairs, name, value);
                    }
                    return;
                }

                if let Some(cookies) = map.get("cookies") {
                    collect_from_value(cookies, pairs);
                    return;
                }

                for (key, value) in map {
                    if let Some(value) = value.as_str() {
                        push_pair(pairs, key, value);
                    }
                }
            }
            serde_json::Value::String(cookie) => {
                let trimmed = cookie.trim();
                if let Some((name, value)) = trimmed.split_once('=') {
                    push_pair(pairs, name, value);
                }
            }
            _ => {}
        }
    }

    collect_from_value(&value, &mut pairs);
    if pairs.is_empty() {
        return None;
    }

    // Keep latest value for duplicate keys.
    let mut seen = HashSet::new();
    let mut out: Vec<(String, String)> = Vec::new();
    for (name, value) in pairs.into_iter().rev() {
        if seen.insert(name.clone()) {
            out.push((name, value));
        }
    }
    out.reverse();

    Some(
        out.into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

fn normalize_url_with_base(raw_url: &str, base_url: &Url) -> Option<String> {
    let raw_url = raw_url.trim();
    if raw_url.is_empty() {
        return None;
    }
    let lower = raw_url.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with('#')
    {
        return None;
    }

    let mut joined = base_url.join(raw_url).ok()?;
    if !matches!(joined.scheme(), "http" | "https") {
        return None;
    }
    joined.set_fragment(None);
    Some(joined.to_string())
}

fn host_of(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    parsed.host_str().map(|v| v.to_ascii_lowercase())
}

fn looks_like_image_url(url: &str) -> bool {
    let parsed = match Url::parse(url) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let path = parsed.path().to_ascii_lowercase();
    IMAGE_EXTS.iter().any(|ext| path.ends_with(ext))
}

fn sanitize_name(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    out.trim_matches(|ch| ch == '.' || ch == '_').to_string()
}

fn parse_srcset_best(srcset: &str, base_url: &Url) -> Option<String> {
    let mut best_url: Option<String> = None;
    let mut best_score = -1_i64;
    for chunk in srcset.split(',') {
        let part = chunk.trim();
        if part.is_empty() {
            continue;
        }
        let bits: Vec<&str> = part.split_whitespace().collect();
        if bits.is_empty() {
            continue;
        }
        let candidate = normalize_url_with_base(bits[0], base_url)?;
        let mut score = 1_i64;
        if let Some(token) = bits.get(1) {
            let token = token.trim().to_ascii_lowercase();
            if token.ends_with('w') {
                score = token
                    .trim_end_matches('w')
                    .parse::<i64>()
                    .unwrap_or(1)
                    .max(1);
            } else if token.ends_with('x') {
                let parsed = token
                    .trim_end_matches('x')
                    .parse::<f64>()
                    .unwrap_or(1.0)
                    .max(1.0);
                score = (parsed * 1000.0) as i64;
            }
        }

        if score > best_score {
            best_score = score;
            best_url = Some(candidate);
        }
    }
    best_url
}

fn strip_thumbnail_query_params(url: &str) -> String {
    let mut parsed = match Url::parse(url) {
        Ok(v) => v,
        Err(_) => return url.to_string(),
    };
    let pairs: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
    if pairs.is_empty() {
        return url.to_string();
    }

    let original_len = pairs.len();
    let mut kept: Vec<(String, String)> = Vec::new();
    for (k, v) in pairs {
        if URL_QUERY_THUMB_KEYS
            .iter()
            .any(|key| key.eq_ignore_ascii_case(&k))
        {
            continue;
        }
        kept.push((k, v));
    }
    if kept.len() == original_len {
        return url.to_string();
    }

    parsed.set_query(None);
    if !kept.is_empty() {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in kept {
            serializer.append_pair(&k, &v);
        }
        let query = serializer.finish();
        parsed.set_query(Some(&query));
    }
    parsed.to_string()
}

fn guess_fullsize_variants(url: &str) -> Vec<String> {
    let mut variants: Vec<String> = vec![url.to_string()];
    let cleaned_query = strip_thumbnail_query_params(url);
    if cleaned_query != url {
        variants.push(cleaned_query);
    }

    let parsed = match Url::parse(url) {
        Ok(v) => v,
        Err(_) => return dedupe_urls(variants),
    };

    let path = parsed.path().to_string();
    let thumb_re =
        Regex::new(r"(?i)([_-])(thumb|thumbnail|small|sm|tn)\b|\b(thumb|thumbnail|small)[_-]")
            .expect("thumb regex");
    let resized_suffix_re = Regex::new(r"(?i)(.*?)[-_]\d{2,4}x\d{2,4}(\.[a-z0-9]{3,5})$")
        .expect("resized suffix regex");
    let mut path_variants: Vec<String> = vec![
        path.replace("/thumb/", "/"),
        path.replace("/thumbs/", "/"),
        path.replace("/thumbnail/", "/"),
        path.replace("/thumbnails/", "/"),
        path.replace("/cache/", "/"),
        path.replace("/resized/", "/"),
    ];
    path_variants.push(thumb_re.replace_all(&path, "").to_string());
    path_variants.push(resized_suffix_re.replace(&path, "$1$2").to_string());

    for candidate_path in path_variants {
        if candidate_path.is_empty() || candidate_path == path {
            continue;
        }
        let mut updated = parsed.clone();
        updated.set_path(&candidate_path);
        variants.push(updated.to_string());
    }

    if is_pinterest_asset_url(url) {
        let segments = parsed
            .path_segments()
            .map(|segments| segments.collect::<Vec<_>>())
            .unwrap_or_default();
        if let Some(first) = segments.first() {
            let looks_like_sized_bucket = !first.eq_ignore_ascii_case("originals")
                && first
                    .chars()
                    .all(|ch| ch.is_ascii_digit() || ch == 'x' || ch == 'X');
            if looks_like_sized_bucket && segments.len() > 1 {
                let mut updated = parsed.clone();
                updated.set_path(&format!("/originals/{}", segments[1..].join("/")));
                variants.push(updated.to_string());
            }
        }

        let original_path = parsed.path().to_string();
        if original_path.to_ascii_lowercase().ends_with(".webp") {
            for ext in [".jpg", ".jpeg"] {
                let next_path = format!(
                    "{}{}",
                    original_path[..original_path.len() - 5].to_string(),
                    ext
                );
                let mut updated = parsed.clone();
                updated.set_path(&next_path);
                variants.push(updated.to_string());
            }
        }

        let query_pairs: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
        if query_pairs.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("format") && value.eq_ignore_ascii_case("webp")
        }) {
            for format in ["jpg", "jpeg"] {
                let mut updated = parsed.clone();
                let mut serializer = url::form_urlencoded::Serializer::new(String::new());
                for (key, value) in &query_pairs {
                    if key.eq_ignore_ascii_case("format") {
                        serializer.append_pair(key, format);
                    } else {
                        serializer.append_pair(key, value);
                    }
                }
                let query = serializer.finish();
                updated.set_query(Some(&query));
                variants.push(updated.to_string());
            }
        }
    }

    dedupe_urls(variants)
}

fn dedupe_urls(values: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(values.len());
    let mut seen = HashSet::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

fn keyword_match(value: &str, keywords: &[&str]) -> bool {
    let lowered = value.to_ascii_lowercase();
    keywords.iter().any(|keyword| lowered.contains(keyword))
}

fn keyword_match_dynamic(value: &str, keywords: &[String]) -> bool {
    let lowered = value.to_ascii_lowercase();
    keywords.iter().any(|keyword| lowered.contains(keyword))
}

fn parse_dimension_attr(tag: &ElementRef<'_>, key: &str) -> Option<i64> {
    let raw = tag.value().attr(key)?.trim().trim_end_matches("px");
    raw.parse::<i64>().ok().filter(|v| *v >= 0)
}

fn collect_tag_text(tag: &ElementRef<'_>) -> String {
    [
        tag.value().attr("class").unwrap_or(""),
        tag.value().attr("id").unwrap_or(""),
        tag.value().attr("alt").unwrap_or(""),
        tag.value().attr("title").unwrap_or(""),
        tag.value().attr("aria-label").unwrap_or(""),
        tag.value().attr("data-type").unwrap_or(""),
        tag.value().attr("data-kind").unwrap_or(""),
    ]
    .join(" ")
}

fn looks_like_noise_image_url(url: &str) -> bool {
    keyword_match(url, NOISE_IMAGE_MARKERS)
}

fn is_likely_noise_image(tag: &ElementRef<'_>, url: &str) -> bool {
    if looks_like_noise_image_url(url) {
        return true;
    }

    let attrs = collect_tag_text(tag);
    if keyword_match(&attrs, NOISE_IMAGE_MARKERS) {
        return true;
    }

    let width = parse_dimension_attr(tag, "width");
    let height = parse_dimension_attr(tag, "height");
    match (width, height) {
        (Some(w), Some(h)) if w <= 96 && h <= 96 => true,
        (Some(w), _) if w <= 32 => true,
        (_, Some(h)) if h <= 32 => true,
        _ => false,
    }
}

fn is_likely_thumbnail_image(tag: &ElementRef<'_>, url: &str) -> bool {
    if keyword_match(url, THUMB_HINTS) {
        return true;
    }

    let attrs = collect_tag_text(tag);
    if keyword_match(&attrs, THUMB_ATTR_MARKERS) {
        return true;
    }

    let width = parse_dimension_attr(tag, "width");
    let height = parse_dimension_attr(tag, "height");
    match (width, height) {
        (Some(w), Some(h)) if w <= 360 && h <= 360 => true,
        (Some(w), _) if w <= 240 => true,
        (_, Some(h)) if h <= 180 => true,
        _ => false,
    }
}

fn is_likely_image_asset_link(url: &str) -> bool {
    if looks_like_image_url(url) {
        return true;
    }
    let lower = url.to_ascii_lowercase();
    [
        "/attachment/",
        "/attachments/",
        "/upload/",
        "/uploads/",
        "/media/",
        "/image/",
        "/images/",
        "/photo/",
        "/photos/",
        "/gallery/",
        "image_id=",
        "attachment_id=",
        "photo_id=",
    ]
    .iter()
    .any(|token| lower.contains(token))
}

fn is_probable_iframe_content_link(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    IFRAME_CONTENT_HINTS
        .iter()
        .any(|token| lower.contains(token))
}

fn looks_like_resized_variant(url: &str) -> bool {
    let parsed = match Url::parse(url) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let segment = parsed
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .unwrap_or("");
    let stem = Path::new(segment)
        .file_stem()
        .map(|v| v.to_string_lossy().to_string())
        .unwrap_or_default();
    if stem.is_empty() {
        return false;
    }

    let token = stem
        .rsplit_once('-')
        .map(|(_, rhs)| rhs)
        .or_else(|| stem.rsplit_once('_').map(|(_, rhs)| rhs));
    let Some(token) = token else {
        return false;
    };
    let Some((w, h)) = token.split_once('x') else {
        return false;
    };
    if w.len() < 2 || w.len() > 4 || h.len() < 2 || h.len() > 4 {
        return false;
    }
    w.chars().all(|ch| ch.is_ascii_digit()) && h.chars().all(|ch| ch.is_ascii_digit())
}

fn is_explicit_full_candidate(url: &str) -> bool {
    !keyword_match(url, THUMB_HINTS)
        && !looks_like_noise_image_url(url)
        && !looks_like_resized_variant(url)
}

fn is_strong_full_candidate(url: &str) -> bool {
    !keyword_match(url, THUMB_HINTS)
        && !looks_like_noise_image_url(url)
        && !looks_like_resized_variant(url)
}

fn is_pinterest_asset_url(url: &str) -> bool {
    host_of(url)
        .map(|host| host.ends_with("pinimg.com") || host.ends_with("pinterest.com"))
        .unwrap_or(false)
}

fn preferred_image_format_score(url: &str, content_type: &str) -> i32 {
    let path = Url::parse(url)
        .ok()
        .map(|parsed| parsed.path().to_ascii_lowercase())
        .unwrap_or_default();
    let content_type = content_type.to_ascii_lowercase();
    if path.ends_with(".jpg") || path.ends_with(".jpeg") || content_type.contains("jpeg") {
        16
    } else if path.ends_with(".png") || content_type.contains("png") {
        8
    } else if path.ends_with(".webp") || content_type.contains("webp") {
        -6
    } else if path.ends_with(".avif") || content_type.contains("avif") {
        -8
    } else if path.ends_with(".heic") || content_type.contains("heic") {
        -8
    } else {
        0
    }
}

fn candidate_url_score(url: &str) -> i32 {
    let mut score = 0_i32;
    if is_strong_full_candidate(url) {
        score += 100;
    }
    if is_likely_image_asset_link(url) {
        score += 35;
    }
    if keyword_match(url, THUMB_HINTS) {
        score -= 60;
    }
    if looks_like_resized_variant(url) {
        score -= 50;
    }
    if looks_like_noise_image_url(url) {
        score -= 120;
    }
    if is_pinterest_asset_url(url) && url.to_ascii_lowercase().contains("/originals/") {
        score += 32;
    }
    score += preferred_image_format_score(url, "");
    score
}

fn is_likely_profile_image(tag: &ElementRef<'_>, url: &str) -> bool {
    if keyword_match(url, PROFILE_MARKERS) {
        return true;
    }

    let mut attrs_to_scan: Vec<String> = vec![collect_tag_text(tag)];

    if let Some(parent) = tag.parent().and_then(ElementRef::wrap) {
        attrs_to_scan.push(collect_tag_text(&parent));
        for attr in ["class", "id", "aria-label", "title"] {
            if let Some(value) = parent.value().attr(attr) {
                attrs_to_scan.push(value.to_string());
            }
        }
    }

    attrs_to_scan
        .iter()
        .any(|text| keyword_match(text, PROFILE_MARKERS))
}

fn extract_image_candidates(document: &Html, page_url: &str) -> Vec<ImageCandidate> {
    image_candidates(document, page_url).into_iter().map(|(candidate, _)| candidate).collect()
}

/// WP-0373: what the page itself gives for one candidate: its own link (the best of the tag's own
/// links), the tag's alt text and size attributes, and whether the tag is a link to something
/// (an anchor or a frame) and not an `img`.
struct CandidateTag {
    given: String,
    alt: String,
    width: Option<i64>,
    height: Option<i64>,
    link_only: bool,
}

/// The candidates of `extract_image_candidates`, each with what its tag gives.
fn image_candidates(document: &Html, page_url: &str) -> Vec<(ImageCandidate, CandidateTag)> {
    let base_url = match Url::parse(page_url) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };

    let mut out: Vec<(ImageCandidate, CandidateTag)> = Vec::new();
    let selector_img = Selector::parse("img").expect("img selector");
    let selector_anchor = Selector::parse("a[href]").expect("anchor selector");
    let selector_iframe = Selector::parse("iframe[src], frame[src]").expect("iframe selector");

    for img in document.select(&selector_img) {
        let mut urls: Vec<String> = Vec::new();
        let mut has_anchor_image_asset = false;

        if let Some(srcset) = img.value().attr("srcset") {
            if let Some(best) = parse_srcset_best(srcset, &base_url) {
                urls.push(best);
            }
        }

        for attr in IMAGE_ATTRS {
            if let Some(raw) = img.value().attr(attr) {
                if let Some(normalized) = normalize_url_with_base(raw, &base_url) {
                    urls.push(normalized);
                }
            }
        }

        let own = best_given(&urls);
        if let Some(parent) = img.parent().and_then(ElementRef::wrap) {
            if parent.value().name() == "a" {
                for attr in ANCHOR_IMAGE_ATTRS {
                    if let Some(raw) = parent.value().attr(attr) {
                        if let Some(anchor_url) = normalize_url_with_base(raw, &base_url) {
                            if is_likely_image_asset_link(&anchor_url) {
                                has_anchor_image_asset = true;
                                urls.insert(0, anchor_url);
                            }
                        }
                    }
                }
            }
        }
        let given = own.or_else(|| best_given(&urls)).unwrap_or_default();

        let has_explicit_strong_full = urls.iter().any(|url| is_explicit_full_candidate(url));

        let mut deduped_urls: Vec<String> = Vec::new();
        let mut seen_url = HashSet::new();
        for candidate in urls {
            for variant in guess_fullsize_variants(&candidate) {
                if seen_url.insert(variant.clone()) {
                    deduped_urls.push(variant);
                }
            }
        }
        deduped_urls.sort_by_key(|url| Reverse(candidate_url_score(url)));

        if deduped_urls.is_empty() {
            continue;
        }

        let has_strong_full = deduped_urls.iter().any(|url| is_strong_full_candidate(url));
        let likely_thumb = is_likely_thumbnail_image(&img, &deduped_urls[0]);
        if likely_thumb && !has_anchor_image_asset && !has_explicit_strong_full {
            continue;
        }
        let profile = is_likely_profile_image(&img, &deduped_urls[0]);
        let noise = is_likely_noise_image(&img, &deduped_urls[0]);
        let skip_profile = profile || (noise && !has_strong_full);
        let tag = CandidateTag {
            given,
            alt: img.value().attr("alt").unwrap_or("").to_string(),
            width: parse_dimension_attr(&img, "width"),
            height: parse_dimension_attr(&img, "height"),
            link_only: false,
        };
        out.push((ImageCandidate {
            page_url: page_url.to_string(),
            urls: deduped_urls,
            skip_profile,
        }, tag));
    }

    for a in document.select(&selector_anchor) {
        let mut urls: Vec<String> = Vec::new();
        for attr in ANCHOR_IMAGE_ATTRS {
            let Some(raw) = a.value().attr(attr) else {
                continue;
            };
            let Some(normalized) = normalize_url_with_base(raw, &base_url) else {
                continue;
            };
            if is_likely_image_asset_link(&normalized) {
                urls.push(normalized);
            }
        }
        if urls.is_empty() {
            continue;
        }
        let has_explicit_strong_full = urls.iter().any(|url| is_explicit_full_candidate(url));
        let given = best_given(&urls).unwrap_or_default();

        let mut deduped_urls: Vec<String> = Vec::new();
        let mut seen_url = HashSet::new();
        for candidate in urls {
            for variant in guess_fullsize_variants(&candidate) {
                if seen_url.insert(variant.clone()) {
                    deduped_urls.push(variant);
                }
            }
        }
        deduped_urls.sort_by_key(|url| Reverse(candidate_url_score(url)));
        if deduped_urls.is_empty() {
            continue;
        }

        let attrs = collect_tag_text(&a);
        let first = &deduped_urls[0];
        let has_strong_full = deduped_urls.iter().any(|url| is_strong_full_candidate(url));
        if keyword_match(first, THUMB_HINTS)
            && !has_strong_full
            && !has_explicit_strong_full
            && keyword_match(&attrs, THUMB_ATTR_MARKERS)
        {
            continue;
        }
        let skip_profile = keyword_match(first, PROFILE_MARKERS)
            || keyword_match(first, NOISE_IMAGE_MARKERS)
            || keyword_match(&attrs, PROFILE_MARKERS)
            || keyword_match(&attrs, NOISE_IMAGE_MARKERS);

        out.push((ImageCandidate {
            page_url: page_url.to_string(),
            urls: deduped_urls,
            skip_profile,
        }, CandidateTag { given, alt: String::new(), width: None, height: None, link_only: true }));
    }

    for frame in document.select(&selector_iframe) {
        let Some(raw_src) = frame.value().attr("src") else {
            continue;
        };
        let Some(normalized) = normalize_url_with_base(raw_src, &base_url) else {
            continue;
        };
        if looks_like_noise_image_url(&normalized) {
            continue;
        }
        if !looks_like_image_url(&normalized)
            && !is_likely_image_asset_link(&normalized)
            && !is_probable_iframe_content_link(&normalized)
        {
            continue;
        }

        out.push((ImageCandidate {
            page_url: page_url.to_string(),
            urls: {
                let mut variants = guess_fullsize_variants(&normalized);
                variants.sort_by_key(|url| Reverse(candidate_url_score(url)));
                variants
            },
            skip_profile: false,
        }, CandidateTag { given: normalized, alt: String::new(), width: None, height: None, link_only: true }));
    }

    let mut deduped = Vec::new();
    let mut seen_first_url = HashSet::new();
    for candidate in out {
        let Some(first) = candidate.0.urls.first() else {
            continue;
        };
        if !seen_first_url.insert(first.clone()) {
            continue;
        }
        deduped.push(candidate);
    }
    deduped
}

/// The best of the links a tag itself gives (the first of the highest `candidate_url_score`).
fn best_given(urls: &[String]) -> Option<String> {
    let best = urls.iter().map(|url| candidate_url_score(url)).max()?;
    urls.iter().find(|url| candidate_url_score(url) == best).cloned()
}

fn is_next_link(tag: &ElementRef<'_>, href: &str) -> bool {
    let rel = tag.value().attr("rel").unwrap_or("").to_ascii_lowercase();
    if rel.contains("next") {
        return true;
    }

    let text = element_text(tag).to_ascii_lowercase();
    let attrs = [
        tag.value().attr("class").unwrap_or(""),
        tag.value().attr("id").unwrap_or(""),
        tag.value().attr("aria-label").unwrap_or(""),
        tag.value().attr("title").unwrap_or(""),
    ]
    .join(" ")
    .to_ascii_lowercase();
    let href_l = href.to_ascii_lowercase();

    if keyword_match(&text, NEXT_TEXT_MARKERS) {
        return true;
    }
    if keyword_match(&attrs, &["next", "pagination", "pager", "older", "newer"]) {
        return true;
    }
    href_l.contains("?page=")
        || href_l.contains("&page=")
        || href_l.contains("?p=")
        || href_l.contains("&p=")
}

fn is_probable_content_link(tag: &ElementRef<'_>, href: &str) -> bool {
    let href_l = href.to_ascii_lowercase();
    let attrs = [
        tag.value().attr("class").unwrap_or(""),
        tag.value().attr("id").unwrap_or(""),
        tag.value().attr("rel").unwrap_or(""),
        tag.value().attr("title").unwrap_or(""),
        tag.value().attr("aria-label").unwrap_or(""),
    ]
    .join(" ")
    .to_ascii_lowercase();
    let text = element_text(tag).to_ascii_lowercase();

    if [
        "/post",
        "/posts/",
        "/blog/",
        "/article",
        "/topic",
        "/thread",
        "/forum/",
        "/photo/",
        "/photos/",
        "/gallery/",
        "/attachment/",
        "/attachments/",
        "/media/",
        "/image/",
        "/images/",
    ]
    .iter()
    .any(|token| href_l.contains(token))
    {
        return true;
    }

    if [
        "post",
        "entry",
        "topic",
        "thread",
        "article",
        "photo",
        "gallery",
        "attachment",
        "media",
    ]
    .iter()
    .any(|token| attrs.contains(token) || text.contains(token))
    {
        return true;
    }

    let selector_img = Selector::parse("img").expect("img selector");
    if tag.select(&selector_img).next().is_some() && !looks_like_image_url(href) {
        return true;
    }

    false
}

fn discover_links(
    document: &Html,
    page_url: &str,
    follow_content_links: bool,
) -> (HashSet<String>, HashSet<String>) {
    let base_url = match Url::parse(page_url) {
        Ok(v) => v,
        Err(_) => return (HashSet::new(), HashSet::new()),
    };
    let mut next_links = HashSet::new();
    let mut content_links = HashSet::new();

    let selector_link = Selector::parse("link[href]").expect("link selector");
    let selector_anchor = Selector::parse("a[href]").expect("a selector");
    let selector_iframe = Selector::parse("iframe[src], frame[src]").expect("iframe selector");

    for link in document.select(&selector_link) {
        let Some(href) = link.value().attr("href") else {
            continue;
        };
        let Some(normalized) = normalize_url_with_base(href, &base_url) else {
            continue;
        };
        let rel = link.value().attr("rel").unwrap_or("").to_ascii_lowercase();
        if rel.contains("next") {
            next_links.insert(normalized);
        }
    }

    for a in document.select(&selector_anchor) {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let Some(normalized) = normalize_url_with_base(href, &base_url) else {
            continue;
        };
        if is_next_link(&a, &normalized) {
            next_links.insert(normalized.clone());
        }
        if follow_content_links && is_probable_content_link(&a, &normalized) {
            content_links.insert(normalized);
            continue;
        }
        if follow_content_links
            && is_likely_image_asset_link(&normalized)
            && !looks_like_image_url(&normalized)
        {
            // Follow attachment/gallery pages that are likely to hold full-size images.
            content_links.insert(normalized);
        }
    }

    if follow_content_links {
        for frame in document.select(&selector_iframe) {
            let Some(raw_src) = frame.value().attr("src") else {
                continue;
            };
            let Some(normalized) = normalize_url_with_base(raw_src, &base_url) else {
                continue;
            };
            if looks_like_noise_image_url(&normalized) {
                continue;
            }
            if looks_like_image_url(&normalized)
                || is_likely_image_asset_link(&normalized)
                || is_probable_iframe_content_link(&normalized)
            {
                content_links.insert(normalized);
            }
        }
    }

    (next_links, content_links)
}

fn download_candidate_image(
    agent: &ureq::Agent,
    candidate: &ImageCandidate,
    output_dir: &Path,
    seen_hashes: &mut HashSet<String>,
    skip_url_keywords: &[String],
    auth_cookie: Option<&str>,
    acquisition: &mut impl ImageAcquisition,
    retry_url: Option<&str>,
) -> Result<(CandidateStatus, Option<String>, Option<u64>, Option<String>)> {
    if candidate.skip_profile {
        return Ok((CandidateStatus::SkippedProfile, None, None, None));
    }
    match acquisition.admit_candidate(&candidate.page_url, &candidate.urls)? {
        ImageAdmission::Acquire => {}
        ImageAdmission::Existing => return Ok((CandidateStatus::Duplicate, None, None, None)),
        ImageAdmission::Deleted => return Ok((CandidateStatus::SkippedDeleted, None, None, None)),
    }

    struct DownloadedVariant {
        url: String,
        content_type: String,
        data: Vec<u8>,
        digest: String,
    }

    let mut queue: VecDeque<String> = match retry_url {
        Some(url) => VecDeque::from([url.to_string()]),
        None => candidate.urls.iter().cloned().collect(),
    };
    let mut visited: HashSet<String> = HashSet::new();
    let mut saw_custom_skip = false;
    let mut saw_duplicate: Option<(u64, String)> = None;
    let mut best: Option<DownloadedVariant> = None;
    let mut retryable = None;
    let mut failure = "Image source could not be verified";
    let network_origin = acquisition.request_origin();
    // WP-0367: a Sourcebook job's pictures and nested pages go through its port (pacing waits there are short).
    let (port, key) = (acquisition.fetch_port(), acquisition.job_key());

    while let Some(url) = queue.pop_front() {
        if visited.len() >= MAX_INLINE_RESOLVE_PAGES {
            break;
        }
        if !visited.insert(url.clone()) {
            continue;
        }

        if !allows_image_request(network_origin.as_ref(), &url) {
            failure = "Image URL is outside the owned fixture origin";
            continue;
        }
        if keyword_match_dynamic(&url, skip_url_keywords) {
            saw_custom_skip = true;
            continue;
        }
        if looks_like_noise_image_url(&url) {
            continue;
        }

        match acquisition.admit_variant(&url)? {
            ImageAdmission::Acquire => {}
            ImageAdmission::Existing => return Ok((CandidateStatus::Duplicate, None, None, None)),
            ImageAdmission::Deleted => return Ok((CandidateStatus::SkippedDeleted, None, None, None)),
        }
        if let Some(port) = &port {
            // WP-0367: the picture through the port; a nested page is seen, a picture body checked whole.
            let stopped = |stop| Ok((CandidateStatus::Stopped(stop), None, None, None));
            let reply = match port.get(&key, &url, RequestKind::Picture, &|| false) {
                Ok(reply) => reply,
                Err(FetchFailure::Stop(stop)) => return stopped(stop),
                Err(FetchFailure::Skip { reason, .. }) => { failure = reason.word(); continue; }
            };
            if !(200..300).contains(&reply.status) {
                failure = image_http_failure(reply.status);
                continue;
            }
            let content_type = reply.content_type.to_ascii_lowercase();
            if !content_type.contains("image") && !looks_like_image_url(&url) {
                if !is_html_content_type(&content_type) || reply.body.is_empty() { continue; }
                let nested = extract_nested_image_urls(&String::from_utf8_lossy(&reply.body), &url);
                if let Err(FetchFailure::Stop(stop)) = port.page_seen(&key, &url, nested.len(), 0, false, reply.widget_marker) {
                    return stopped(stop);
                }
                for nested_url in nested {
                    if queue.len() >= MAX_INLINE_RESOLVE_PAGES { break; }
                    if visited.contains(&nested_url) { continue; }
                    if keyword_match_dynamic(&nested_url, skip_url_keywords) { saw_custom_skip = true; continue; }
                    queue.push_back(nested_url);
                }
                continue;
            }
            let prefix = String::from_utf8_lossy(&reply.body[..reply.body.len().min(256)]).trim_start().to_ascii_lowercase();
            if reply.body.is_empty() { continue; }
            if is_html_content_type(&content_type) || prefix.starts_with("<html") || prefix.starts_with("<!doctype html") {
                failure = "Image link returned a page or an unverified image";
                continue;
            }
            let size = reply.body.len();
            if (size < 4_096 && keyword_match(&url, THUMB_HINTS)) || (size < 1_500 && looks_like_noise_image_url(&url)) { continue; }
            match port.check_picture(&reply) {
                Ok(()) => {}
                Err(FetchFailure::Stop(stop)) => return stopped(stop),
                Err(FetchFailure::Skip { reason, .. }) => { failure = reason.word(); continue; }
            }
            // No in-run hash shortcut: the same bytes from a second link reach the capture port.
            let digest = hex::encode(Sha256::digest(&reply.body));
            if best.as_ref().is_none_or(|current| prefer_downloaded_variant(&url, &content_type, size, &current.url, &current.content_type, current.data.len())) {
                best = Some(DownloadedVariant { url, content_type, data: reply.body, digest });
            }
            continue;
        }
        let mut response = match call_get_with_cookie(agent, &url, auth_cookie) {
            Ok(resp) => resp,
            Err(_) => {
                failure = "Connection failed before the image could be verified";
                continue;
            }
        };
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            failure = image_http_failure(status);
            continue;
        }
        let exact_response = Url::parse(&url).ok().is_some_and(|requested|
            Url::parse(&response.get_uri().to_string()).is_ok_and(|final_url| final_url == requested)
        );
        if retry_url.is_some() && !exact_response {
            failure = "Image retry redirected away from the verified image";
            continue;
        }

        let content_type = header_string(&response, "content-type");

        if !content_type.contains("image") && !looks_like_image_url(&url) {
            if retry_url.is_some() || !is_html_content_type(&content_type) {
                continue;
            }

            let mut html_buf = Vec::new();
            if response
                .body_mut()
                .as_reader()
                .take(MAX_INLINE_HTML_BYTES)
                .read_to_end(&mut html_buf)
                .is_err()
            {
                continue;
            }
            if html_buf.is_empty() {
                continue;
            }

            let html = String::from_utf8_lossy(&html_buf).into_owned();
            let nested = extract_nested_image_urls(&html, &url);
            for nested_url in nested {
                if queue.len() >= MAX_INLINE_RESOLVE_PAGES {
                    break;
                }
                if visited.contains(&nested_url) {
                    continue;
                }
                if keyword_match_dynamic(&nested_url, skip_url_keywords) {
                    saw_custom_skip = true;
                    continue;
                }
                queue.push_back(nested_url);
            }
            continue;
        }

        let mut data = Vec::new();
        if let Err(error) = response
            .body_mut()
            .as_reader()
            .read_to_end(&mut data)
        {
            failure = "Image connection ended before the transfer completed";
            if exact_response && has_image_signature(&data) && matches!(
                error.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::TimedOut |
                std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset |
                std::io::ErrorKind::BrokenPipe
            ) {
                retryable = Some(CandidateStatus::Retryable { url, reason: failure });
            }
            continue;
        }

        if data.is_empty() {
            continue;
        }
        let prefix = String::from_utf8_lossy(&data[..data.len().min(256)]).trim_start().to_ascii_lowercase();
        if is_html_content_type(&content_type) || prefix.starts_with("<html") ||
            prefix.starts_with("<!doctype html") || (retry_url.is_some() && !has_image_signature(&data)) {
            failure = "Image link returned a page or an unverified image";
            continue;
        }
        if data.len() < 512 && keyword_match(&url, THUMB_HINTS) {
            continue;
        }
        if data.len() < 1_500 && looks_like_noise_image_url(&url) {
            continue;
        }
        if data.len() < 4_096 && keyword_match(&url, THUMB_HINTS) {
            continue;
        }

        let digest = {
            let mut hasher = Sha256::new();
            hasher.update(&data);
            let out = hasher.finalize();
            hex::encode(out)
        };
        if seen_hashes.contains(&digest) {
            if saw_duplicate.is_none() {
                saw_duplicate = Some((data.len() as u64, digest));
            }
            continue;
        }

        let replace = match &best {
            None => true,
            Some(current) => prefer_downloaded_variant(
                &url,
                &content_type,
                data.len(),
                &current.url,
                &current.content_type,
                current.data.len(),
            ),
        };
        if replace {
            best = Some(DownloadedVariant {
                url,
                content_type,
                data,
                digest,
            });
        }
    }

    if let Some(chosen) = best {
        let ext = guess_extension(&chosen.url, &chosen.content_type);
        let size = Some(chosen.data.len() as u64);
        match acquisition.capture_picture(&candidate.page_url, &chosen.url, &candidate.urls, &chosen.data, &chosen.digest, ext)? {
            Some(CaptureOutcome::Stored { path }) =>
                return Ok((CandidateStatus::Downloaded, Some(path.to_string_lossy().to_string()), size, Some(chosen.digest))),
            Some(CaptureOutcome::SecondFind) => return Ok((CandidateStatus::Duplicate, None, size, Some(chosen.digest))),
            Some(CaptureOutcome::Skipped { reason, .. }) => return Ok((CandidateStatus::Failed(reason.word()), None, None, None)),
            Some(CaptureOutcome::Stop(stop)) => return Ok((CandidateStatus::Stopped(stop), None, None, None)),
            None => {}
        }
        let stem_raw = Url::parse(&chosen.url)
            .ok()
            .and_then(|parsed| {
                parsed
                    .path_segments()
                    .and_then(|mut segments| segments.next_back().map(str::to_string))
            })
            .and_then(|name| {
                Path::new(&name)
                    .file_stem()
                    .map(|v| v.to_string_lossy().to_string())
            })
            .unwrap_or_else(|| "image".to_string());
        let stem = {
            let value = sanitize_name(&stem_raw);
            if value.is_empty() {
                "image".to_string()
            } else {
                value
            }
        };
        let filename = format!("{stem}_{}{}", &chosen.digest[..12], ext);
        let out_path = output_dir.join(filename);
        let output_guard = crate::library::PhysicalOutputGuard::acquire(&out_path)?;
        acquisition.before_write(&chosen.url)?;
        let created = write_selected_image(&out_path, &chosen.data, &chosen.digest)?;
        let created_identity = if created { output_file_identity(&out_path)? } else { None };
        if let Err(error) = acquisition.finalize_guarded(&candidate.page_url, &chosen.url, &candidate.urls, &out_path, &output_guard) {
            let unchanged = if created {
                std::fs::read(&out_path).map(|bytes| hex::encode(Sha256::digest(&bytes)) == chosen.digest).unwrap_or(false)
            } else { false };
            let same_identity = created_identity.is_some() && output_file_identity(&out_path).ok().flatten() == created_identity;
            let cleanup_allowed = created && unchanged && same_identity && acquisition.cleanup_failed_output(&out_path)?;
            if cleanup_allowed {
                if let Err(cleanup_error) = std::fs::remove_file(&out_path) {
                    if cleanup_error.kind() != std::io::ErrorKind::NotFound {
                        return Err(EngineError::InstallFailed(format!(
                            "{error}; newly created unregistered image could not be removed: {cleanup_error}"
                        )));
                    }
                }
            }
            if created && !cleanup_allowed {
                return Err(EngineError::InstallFailed(format!("{error}; image bytes preserved because concurrent canonical ownership cannot be excluded: {}", out_path.display())));
            }
            return Err(error);
        }

        seen_hashes.insert(chosen.digest.clone());
        return Ok((
            CandidateStatus::Downloaded,
            Some(out_path.to_string_lossy().to_string()),
            Some(chosen.data.len() as u64),
            Some(chosen.digest),
        ));
    }

    if let Some((bytes, digest)) = saw_duplicate {
        return Ok((CandidateStatus::Duplicate, None, Some(bytes), Some(digest)));
    }

    if let Some(retry) = retryable {
        Ok((retry, None, None, None))
    } else if saw_custom_skip {
        Ok((CandidateStatus::SkippedCustomKeyword, None, None, None))
    } else {
        Ok((CandidateStatus::Failed(failure), None, None, None))
    }
}

fn has_image_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xff\xd8\xff") || bytes.starts_with(b"\x89PNG\r\n\x1a\n") ||
        bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") ||
        bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") ||
        (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")) ||
        (bytes.get(4..8) == Some(b"ftyp") && matches!(
            bytes.get(8..12), Some(b"avif" | b"avis" | b"heic" | b"heix")
        ))
}

fn image_http_failure(status: u16) -> &'static str {
    match status {
        401 | 403 => "Image source denied access",
        404 => "Image source link was unavailable (HTTP 404)",
        410 => "Image source link was removed (HTTP 410)",
        429 => "Image source requested a cooldown (HTTP 429)",
        _ => "Image source returned an unsuccessful HTTP response",
    }
}

fn output_file_identity(path: &Path) -> Result<Option<(u64, u64)>> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
        let file = std::fs::File::open(path)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Some((info.dwVolumeSerialNumber as u64, ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64)))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(path)?;
        Ok(Some((metadata.dev(), metadata.ino())))
    }
    #[cfg(not(any(windows, unix)))]
    { let _ = path; Ok(None) }
}

fn write_selected_image(path: &Path, data: &[u8], expected_digest: &str) -> Result<bool> {
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            if let Err(error) = file.write_all(data) {
                drop(file);
                let cleanup = std::fs::remove_file(path);
                return Err(EngineError::InstallFailed(format!(
                    "image write failed: {error}; partial-file cleanup: {cleanup:?}"
                )));
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = std::fs::read(path)?;
            if hex::encode(Sha256::digest(&existing)) != expected_digest {
                return Err(EngineError::InstallFailed(
                    "image output name conflicts with different existing bytes; existing file was preserved".into()
                ));
            }
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

fn prefer_downloaded_variant(
    new_url: &str,
    new_content_type: &str,
    new_bytes: usize,
    current_url: &str,
    current_content_type: &str,
    current_bytes: usize,
) -> bool {
    let new_thumb_like = is_thumbnail_like_url(new_url);
    let current_thumb_like = is_thumbnail_like_url(current_url);
    if new_thumb_like != current_thumb_like {
        return !new_thumb_like;
    }

    let new_score = candidate_url_score(new_url);
    let current_score = candidate_url_score(current_url);
    if new_score != current_score {
        return new_score > current_score;
    }

    let new_format_score = preferred_image_format_score(new_url, new_content_type);
    let current_format_score = preferred_image_format_score(current_url, current_content_type);
    let size_gap_is_small = {
        let smaller = new_bytes.min(current_bytes);
        let larger = new_bytes.max(current_bytes);
        larger == 0 || (smaller as f64 / larger as f64) >= 0.85
    };
    if size_gap_is_small && new_format_score != current_format_score {
        return new_format_score > current_format_score;
    }

    if new_bytes != current_bytes {
        return new_bytes > current_bytes;
    }

    new_url.len() < current_url.len()
}

fn is_thumbnail_like_url(url: &str) -> bool {
    keyword_match(url, THUMB_HINTS) || looks_like_resized_variant(url)
}

fn extract_nested_image_urls(html: &str, page_url: &str) -> Vec<String> {
    let document = Html::parse_document(html);
    let mut urls: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for candidate in extract_image_candidates(&document, page_url) {
        if candidate.skip_profile {
            continue;
        }
        for url in candidate.urls {
            if seen.insert(url.clone()) {
                urls.push(url);
                if urls.len() >= MAX_INLINE_RESOLVE_PAGES {
                    return urls;
                }
            }
        }
    }

    let Ok(base_url) = Url::parse(page_url) else {
        return urls;
    };
    for normalized in meta_image_links(&document, &base_url).into_iter().chain(text_image_links(html, &base_url)) {
        for variant in guess_fullsize_variants(&normalized) {
            if seen.insert(variant.clone()) {
                urls.push(variant);
                if urls.len() >= MAX_INLINE_RESOLVE_PAGES {
                    return urls;
                }
            }
        }
    }

    urls
}

/// The links of `meta[content]` and `link[href]` tags whose property, name or rel names an image
/// or a photo (og:image, twitter:image, image_src), in document order.
fn meta_image_links(document: &Html, base_url: &Url) -> Vec<String> {
    let mut out = Vec::new();
    let selector_meta = Selector::parse("meta[content], link[href]").expect("meta/link selector");
    for tag in document.select(&selector_meta) {
        let marker = tag
            .value()
            .attr("property")
            .or_else(|| tag.value().attr("name"))
            .or_else(|| tag.value().attr("rel"))
            .unwrap_or("")
            .to_ascii_lowercase();
        if !marker.contains("image") && !marker.contains("photo") {
            continue;
        }
        let raw = tag
            .value()
            .attr("content")
            .or_else(|| tag.value().attr("href"))
            .unwrap_or("");
        if let Some(normalized) = normalize_url_with_base(raw, base_url) {
            out.push(normalized);
        }
    }
    out
}

/// The absolute image links written anywhere in the text of an HTML answer, in text order.
fn text_image_links(html: &str, base_url: &Url) -> Vec<String> {
    let unescaped = html.replace("\\/", "/");
    let absolute_image_re = Regex::new(
        r#"(?i)https?://[^"'<>\s]+?\.(?:jpg|jpeg|png|gif|webp|bmp|tif|tiff|svg|avif|heic)(?:\?[^"'<>\s]*)?"#,
    )
    .expect("absolute image regex");
    absolute_image_re.find_iter(&unescaped).filter_map(|m| normalize_url_with_base(m.as_str(), base_url)).collect()
}

/// WP-0373 (VV-0373-TD-010): what one HTML page holds, for `sourcebook.page.read`, read by the
/// crawl's own extractors; nothing is requested. Pictures: the candidates of
/// `extract_image_candidates` the crawl would fetch (no profile or noise picture; an anchor or a
/// frame without an `img` only when its link is an image file, because the crawl learns what such
/// a link holds only by asking for it), then the meta and in-text image links of
/// `extract_nested_image_urls` that no `img` tag names. `picture_link` is the page's own link;
/// `full_size_link` is the link the crawl would try first when that is another link (the anchor
/// around the picture or a guess of `guess_fullsize_variants`), else a guess that scores as high
/// as the page's own link. Links: every `a[href]` once, with its
/// text. The next link: the first `link` or `a` with rel next, else the first anchor by
/// `is_next_link`. `page_url` is the link the answer came from (after a redirect on the site);
/// the page's first `<base href>` is honoured here, and only here.
pub fn page_pictures(html: &str, page_url: &str) -> PageContent {
    let Ok(mut page) = Url::parse(page_url) else {
        return PageContent::default();
    };
    page.set_fragment(None);
    let document = Html::parse_document(html);
    // relative links are read against the page's first <base href> when it is an http or https link
    // (only here: the crawl's own extraction reads them against the page link, as before)
    let selector_base = Selector::parse("base[href]").expect("base selector");
    let base_url = document
        .select(&selector_base)
        .next()
        .and_then(|tag| tag.value().attr("href"))
        .and_then(|raw| page.join(raw.trim()).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|mut url| {
            url.set_fragment(None);
            url
        })
        .unwrap_or_else(|| page.clone());
    let one_line = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let selector_title = Selector::parse("title").expect("title selector");
    let title = document.select(&selector_title).next().map(|t| one_line(element_text(&t))).unwrap_or_default();
    let size = |value: Option<i64>| value.and_then(|v| u32::try_from(v).ok());
    // the link the crawl would try first, when it is not the page's own; else a guess that scores as high
    let full_size = |given: &str, urls: &[String]| match urls.first() {
        Some(first) if first != given => Some(first.clone()),
        _ => {
            let floor = candidate_url_score(given);
            guess_fullsize_variants(given).into_iter().find(|url| url != given && candidate_url_score(url) >= floor)
        }
    };

    let mut pictures: Vec<PagePicture> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (candidate, tag) in image_candidates(&document, base_url.as_str()) {
        if candidate.skip_profile || (tag.link_only && !looks_like_image_url(&tag.given)) {
            continue;
        }
        let given = if tag.given.is_empty() { candidate.urls.first().cloned().unwrap_or_default() } else { tag.given };
        if given.is_empty() || !seen.insert(given.clone()) {
            continue;
        }
        let full_size_link = full_size(&given, &candidate.urls);
        seen.extend(full_size_link.clone());
        pictures.push(PagePicture { picture_link: given, full_size_link, width: size(tag.width), height: size(tag.height), alt: tag.alt.trim().to_string() });
    }

    // every link an img tag names was judged above; the meta and in-text links add the rest
    let selector_img = Selector::parse("img").expect("img selector");
    let mut img_links: HashSet<String> = HashSet::new();
    for img in document.select(&selector_img) {
        let srcset = img.value().attr("srcset").unwrap_or("").split(',').filter_map(|part| part.split_whitespace().next());
        for raw in IMAGE_ATTRS.iter().filter_map(|attr| img.value().attr(attr)).chain(srcset) {
            img_links.extend(normalize_url_with_base(raw, &base_url));
        }
    }
    for given in meta_image_links(&document, &base_url).into_iter().chain(text_image_links(html, &base_url)) {
        if img_links.contains(&given) || looks_like_noise_image_url(&given) || keyword_match(&given, PROFILE_MARKERS) || !seen.insert(given.clone()) {
            continue;
        }
        let mut variants = guess_fullsize_variants(&given);
        variants.sort_by_key(|url| Reverse(candidate_url_score(url)));
        let full_size_link = full_size(&given, &variants);
        seen.extend(full_size_link.clone());
        pictures.push(PagePicture { picture_link: given, full_size_link, width: None, height: None, alt: String::new() });
    }

    let selector_link = Selector::parse("link[href]").expect("link selector");
    let selector_anchor = Selector::parse("a[href]").expect("a selector");
    let rel_next = |tag: &ElementRef<'_>| tag.value().attr("rel").unwrap_or("").to_ascii_lowercase().contains("next");
    let href = |tag: &ElementRef<'_>| tag.value().attr("href").and_then(|raw| normalize_url_with_base(raw, &base_url)).filter(|url| url != page.as_str());
    let mut links: Vec<PageLink> = Vec::new();
    let mut seen_links: HashSet<String> = HashSet::new();
    let mut next_link = document.select(&selector_link).filter(rel_next).find_map(|tag| href(&tag));
    let mut by_rule: Option<String> = None;
    for a in document.select(&selector_anchor) {
        let Some(url) = href(&a) else {
            continue;
        };
        if next_link.is_none() && rel_next(&a) {
            next_link = Some(url.clone());
        }
        if by_rule.is_none() && is_next_link(&a, &url) {
            by_rule = Some(url.clone());
        }
        if seen_links.insert(url.clone()) {
            links.push(PageLink { url, text: one_line(element_text(&a)) });
        }
    }
    PageContent { title, pictures, links, next_link: next_link.or(by_rule) }
}

fn is_html_content_type(content_type: &str) -> bool {
    if content_type.is_empty() {
        return true;
    }
    content_type.contains("text/html") || content_type.contains("application/xhtml+xml")
}

fn call_get_with_cookie(
    agent: &ureq::Agent,
    url: &str,
    auth_cookie: Option<&str>,
) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut request = agent.get(url);
    if let Some(cookie) = auth_cookie {
        let trimmed = cookie.trim();
        if !trimmed.is_empty() {
            request = request.header("Cookie", trimmed);
        }
    }
    request.call()
}

fn allows_image_request(origin: Option<&Origin>, raw: &str) -> bool {
    origin.is_none_or(|origin| Url::parse(raw).is_ok_and(|url| {
        &url.origin() == origin && url.username().is_empty() && url.password().is_none()
    }))
}

fn header_string(response: &ureq::http::Response<ureq::Body>, key: &str) -> String {
    response
        .headers()
        .get(key)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn guess_extension(url: &str, content_type: &str) -> &'static str {
    if let Ok(parsed) = Url::parse(url) {
        let path = parsed.path().to_ascii_lowercase();
        for ext in IMAGE_EXTS {
            if path.ends_with(ext) {
                return ext;
            }
        }
    }

    if content_type.contains("jpeg") {
        ".jpg"
    } else if content_type.contains("png") {
        ".png"
    } else if content_type.contains("gif") {
        ".gif"
    } else if content_type.contains("webp") {
        ".webp"
    } else if content_type.contains("bmp") {
        ".bmp"
    } else if content_type.contains("tiff") {
        ".tiff"
    } else if content_type.contains("svg") {
        ".svg"
    } else if content_type.contains("avif") {
        ".avif"
    } else if content_type.contains("heic") {
        ".heic"
    } else {
        ".jpg"
    }
}

fn status_as_str(value: &CandidateStatus) -> &'static str {
    match value {
        CandidateStatus::Downloaded => "downloaded",
        CandidateStatus::Duplicate => "duplicate",
        CandidateStatus::SkippedProfile => "skipped_profile",
        CandidateStatus::SkippedCustomKeyword => "skipped_custom_keyword",
        CandidateStatus::Failed(_) => "failed_all_variants",
        CandidateStatus::Retryable { .. } => "retry_scheduled",
        CandidateStatus::SkippedDeleted => "skipped_operator_deleted",
        CandidateStatus::Stopped(_) => "stopped",
    }
}

fn candidate_reason(status: &CandidateStatus) -> &str {
    match status {
        CandidateStatus::Failed(reason) | CandidateStatus::Retryable { reason, .. } => reason,
        _ => "",
    }
}

fn write_manifest_header(writer: &mut std::io::BufWriter<std::fs::File>) -> std::io::Result<()> {
    writer.write_all(b"page_url,image_url,status,saved_path,bytes,sha256,variant_count,reason\n")
}

fn write_manifest_row(
    writer: &mut std::io::BufWriter<std::fs::File>,
    columns: &[&str],
) -> std::io::Result<()> {
    let line = columns
        .iter()
        .map(|value| csv_escape(value))
        .collect::<Vec<_>>()
        .join(",");
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        let escaped = value.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        value.to_string()
    }
}

fn element_text(el: &ElementRef<'_>) -> String {
    el.text().collect::<Vec<_>>().join(" ").trim().to_string()
}

fn redact_url_for_log(value: &str) -> String {
    match Url::parse(value) {
        Ok(uri) => {
            let scheme = uri.scheme();
            let authority = uri.host_str().unwrap_or("unknown-host");
            format!("{scheme}://{authority}/...")
        }
        Err(_) => "[invalid-url]".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WP-0373: `page_pictures` on small pages. The crawl's own candidate list of the same page
    /// is unchanged by it (the first link of each candidate, in order).
    fn page(body: &str) -> PageContent {
        let html = format!("<html><head><title>  Gallery \n of  2004-02-29 </title>{body}");
        page_pictures(&html, "https://fan.example.com/g/index.html#top")
    }

    fn picture(page: &PageContent, link: &str) -> PagePicture {
        page.pictures.iter().find(|p| p.picture_link == link).cloned().unwrap_or_else(|| panic!("{link} not in {:?}", page.pictures))
    }

    #[test]
    fn wp0373_page_pictures_img_src_srcset_and_lazy_attributes() {
        let found = page(concat!(
            "</head><body>",
            "<img src=\"/photos/a.jpg\" alt=\" a:b \" width=\"1200\" height=\"800px\">",
            "<img src=\"/photos/b-640.jpg\" srcset=\"/photos/b-640.jpg 640w, /photos/b-1920.jpg 1920w\" alt=\"2004-02-29\">",
            "<img src=\"/static/placeholder.gif\" data-src=\"/photos/c.jpg\">",
            "<img src=\"/static/spacer.gif\" data-lazy-src=\"https://cdn.example.net/d.png?id=7\" alt=\"0f8fad5b-d9cb-469f-a165-70867728950e\">",
            "<img src=\"/photos/a.jpg\" alt=\"again\">",
            "<img src=\"/avatars/user1.jpg\" alt=\"profile\">",
            "<img src=\"/icons/star.png\" width=\"16\" height=\"16\">",
            "</body></html>"
        ));
        assert_eq!(found.title, "Gallery of 2004-02-29");
        let links: Vec<&str> = found.pictures.iter().map(|p| p.picture_link.as_str()).collect();
        assert_eq!(links, [
            "https://fan.example.com/photos/a.jpg", "https://fan.example.com/photos/b-1920.jpg", "https://fan.example.com/photos/c.jpg",
            "https://cdn.example.net/d.png?id=7",
        ]);
        let a = picture(&found, "https://fan.example.com/photos/a.jpg");
        assert_eq!((a.alt.as_str(), a.width, a.height, a.full_size_link), ("a:b", Some(1200), Some(800), None));
        let b = picture(&found, "https://fan.example.com/photos/b-1920.jpg");
        assert_eq!((b.alt.as_str(), b.width, b.height, b.full_size_link), ("2004-02-29", None, None, None), "the largest srcset entry is the picture link");
        assert_eq!(picture(&found, "https://cdn.example.net/d.png?id=7").alt, "0f8fad5b-d9cb-469f-a165-70867728950e");
        assert!(found.links.is_empty() && found.next_link.is_none());
    }

    #[test]
    fn wp0373_page_pictures_anchor_wrapped_thumbnail_and_full_size_guess() {
        let found = page(concat!(
            "</head><body>",
            "<a href=\"/full/1.jpg\"><img src=\"/thumbs/1_small.jpg\" alt=\"one\" width=\"150\" height=\"100\"></a>",
            "<a href=\"/post/2\"><img src=\"/thumbs/2_small.jpg\" width=\"150\" height=\"100\"></a>",
            "<img src=\"/uploads/3-300x200.jpg\" alt=\"three\">",
            "<img src=\"/media/4.jpg?w=300&amp;id=9\">",
            "<a href=\"/files/5.png\">download</a>",
            "<a href=\"/gallery/2\">more</a><a href=\"/attachment/77\">attachment</a><iframe src=\"/embed/9\"></iframe>",
            "</body></html>"
        ));
        let one = picture(&found, "https://fan.example.com/thumbs/1_small.jpg");
        assert_eq!((one.full_size_link.as_deref(), one.alt.as_str(), one.width, one.height), (Some("https://fan.example.com/full/1.jpg"), "one", Some(150), Some(100)));
        // a small thumbnail whose anchor is a page and which has no better link is no picture; its page is a link
        assert!(found.pictures.iter().all(|p| !p.picture_link.contains("/thumbs/2_small")));
        assert!(found.links.iter().any(|l| l.url == "https://fan.example.com/post/2"));
        let three = picture(&found, "https://fan.example.com/uploads/3-300x200.jpg");
        assert_eq!(three.full_size_link.as_deref(), Some("https://fan.example.com/uploads/3.jpg"), "the size suffix is removed");
        let four = picture(&found, "https://fan.example.com/media/4.jpg?w=300&id=9");
        assert_eq!(four.full_size_link.as_deref(), Some("https://fan.example.com/media/4.jpg?id=9"), "the size parameter is removed");
        let five = picture(&found, "https://fan.example.com/files/5.png");
        assert_eq!((five.full_size_link, five.alt.as_str()), (None, ""));
        // a link to a gallery or attachment page, and a frame, are links, not pictures (the crawl would ask what they hold)
        assert_eq!(found.pictures.len(), 4, "{:?}", found.pictures);
        assert!(found.links.iter().any(|l| l.url == "https://fan.example.com/gallery/2") && found.links.iter().any(|l| l.url == "https://fan.example.com/attachment/77"));
        // the crawl's own list of the same page is what it was: the first link of each candidate
        let document = Html::parse_document(&format!("<html><body>{}</body></html>", "<a href=\"/full/1.jpg\"><img src=\"/thumbs/1_small.jpg\"></a><img src=\"/uploads/3-300x200.jpg\">"));
        let firsts: Vec<String> = extract_image_candidates(&document, "https://fan.example.com/g/").into_iter().map(|c| c.urls[0].clone()).collect();
        assert_eq!(firsts, ["https://fan.example.com/full/1.jpg", "https://fan.example.com/uploads/3.jpg"]);
    }

    #[test]
    fn wp0373_page_pictures_meta_and_text_links() {
        let found = page(concat!(
            "<meta property=\"og:image\" content=\"https://cdn.example.net/og/cover.jpg\">",
            "<meta name=\"twitter:image\" content=\"/social/card-600x315.png\">",
            "<link rel=\"image_src\" href=\"https://cdn.example.net/og/cover.jpg\">",
            "<link rel=\"icon\" href=\"/favicon.png\">",
            "</head><body>",
            "<img src=\"https://cdn.example.net/thumbs/1_small.jpg\" width=\"100\" height=\"100\">",
            "<script>var data = {\"full\": \"https:\\/\\/cdn.example.net\\/orig\\/9.jpg\", \"logo\": \"https://cdn.example.net/site-logo.png\", \"thumb\": \"https://cdn.example.net/thumbs/1_small.jpg\"};</script>",
            "</body></html>"
        ));
        let links: Vec<&str> = found.pictures.iter().map(|p| p.picture_link.as_str()).collect();
        assert_eq!(links, ["https://cdn.example.net/og/cover.jpg", "https://fan.example.com/social/card-600x315.png", "https://cdn.example.net/orig/9.jpg"]);
        assert_eq!(picture(&found, "https://fan.example.com/social/card-600x315.png").full_size_link.as_deref(), Some("https://fan.example.com/social/card.png"));
        // the nested extractor of the crawl answers as before for the same text
        let nested = extract_nested_image_urls("<html><head><meta property=\"og:image\" content=\"https://cdn.example.net/og/cover.jpg\"></head><body>\"https:\\/\\/cdn.example.net\\/orig\\/9.jpg\"</body></html>", "https://fan.example.com/g/");
        assert_eq!(nested, ["https://cdn.example.net/og/cover.jpg", "https://cdn.example.net/orig/9.jpg"]);
    }

    #[test]
    fn wp0373_page_pictures_links_and_next_link() {
        let found = page(concat!(
            "</head><body>",
            "<a href=\"/g/index.html\">this page</a><a href=\"#top\">top</a><a href=\"mailto:x@example.com\">mail</a>",
            "<a href=\"/post/1\">  First \n post </a><a href=\"/post/1#comments\">comments</a><a href=\"https://other.example.org/x?y=1\">a:b</a>",
            "<a href=\"/g/index.html?page=1\">1</a><a href=\"/g/index.html?page=3\" rel=\"next\">3</a>",
            "</body></html>"
        ));
        let links: Vec<(&str, &str)> = found.links.iter().map(|l| (l.url.as_str(), l.text.as_str())).collect();
        assert_eq!(links, [
            ("https://fan.example.com/post/1", "First post"), ("https://other.example.org/x?y=1", "a:b"),
            ("https://fan.example.com/g/index.html?page=1", "1"), ("https://fan.example.com/g/index.html?page=3", "3"),
        ]);
        assert_eq!(found.next_link.as_deref(), Some("https://fan.example.com/g/index.html?page=3"), "rel next wins over the first page link");
        let by_rule = page("</head><body><a href=\"/a\">home</a><a href=\"/g/older\">Older posts</a><a href=\"/g/index.html?page=2\">2</a></body></html>");
        assert_eq!(by_rule.next_link.as_deref(), Some("https://fan.example.com/g/older"), "the first anchor by the crawl's next rule");
        let head = page("<link rel=\"next\" href=\"/g/p2\"></head><body><a href=\"/g/older\">Older</a></body></html>");
        assert_eq!(head.next_link.as_deref(), Some("https://fan.example.com/g/p2"));
        // <base href>: relative links are read against it; a base that is no http or https link is ignored;
        // the crawl's own extraction of the same page still reads them against the page link
        let based = "<html><head><base href=\"https://cdn.example.net/files/#x\"><title>t</title></head><body><img src=\"a.jpg\"><a href=\"post/1\">p</a><a href=\"/g/index.html\">root</a></body></html>";
        let found = page_pictures(based, "https://fan.example.com/g/index.html");
        assert_eq!(found.pictures[0].picture_link, "https://cdn.example.net/files/a.jpg");
        let links: Vec<&str> = found.links.iter().map(|l| l.url.as_str()).collect();
        assert_eq!(links, ["https://cdn.example.net/files/post/1", "https://cdn.example.net/g/index.html"]);
        let crawl: Vec<String> = extract_image_candidates(&Html::parse_document(based), "https://fan.example.com/g/index.html").into_iter().map(|c| c.urls[0].clone()).collect();
        assert_eq!(crawl, ["https://fan.example.com/g/a.jpg"]);
        let script_base = page_pictures("<html><head><base href=\"javascript:alert(1)\"></head><body><img src=\"a.jpg\"><a href=\"javascript:alert(2)\">x</a><a href=\"data:text/html,hi\">y</a></body></html>", "https://fan.example.com/g/");
        assert_eq!((script_base.pictures[0].picture_link.as_str(), script_base.links.len()), ("https://fan.example.com/g/a.jpg", 0));
        assert_eq!(page_pictures("<p>", "not a link"), PageContent::default());
        assert_eq!(page_pictures("", "https://fan.example.com/"), PageContent::default());
    }

    #[test]
    fn normalize_http_url_allows_http_https_only() {
        assert!(normalize_http_url("https://example.com").is_ok());
        assert!(normalize_http_url("http://example.com").is_ok());
        assert!(normalize_http_url("ftp://example.com").is_err());
    }

    #[test]
    fn scoped_image_request_rejects_other_loopback_ports_and_userinfo() {
        let origin = Url::parse("http://127.0.0.1:45671/").unwrap().origin();
        assert!(allows_image_request(Some(&origin), "http://127.0.0.1:45671/nested/image.png"));
        assert!(!allows_image_request(Some(&origin), "http://127.0.0.1:45672/image.png"));
        assert!(!allows_image_request(Some(&origin), "http://fixture@127.0.0.1:45671/image.png"));
        assert!(allows_image_request(None, "https://example.invalid/legacy.png"));
    }

    #[test]
    fn build_request_clamps_limits_and_sanitizes_values() {
        let req = build_image_batch_request(
            vec!["https://example.com/blog".to_string()],
            Some(99_999),
            Some(99_999),
            None,
            None,
            vec![
                "avatar".to_string(),
                "avatar".to_string(),
                " profile ".to_string(),
            ],
            Some("Dad Images/2026".to_string()),
            Some(" session=abc ".to_string()),
        )
        .expect("request");
        assert_eq!(req.max_pages, MAX_MAX_PAGES);
        assert_eq!(req.delay_ms, MAX_DELAY_MS);
        assert_eq!(req.skip_url_keywords.len(), 2);
        assert_eq!(req.output_subdir, "dad_images_2026");
        assert_eq!(req.auth_cookie.as_deref(), Some("session=abc"));
        assert!(!req.follow_content_links);
    }

    #[test]
    fn normalize_cookie_accepts_json_cookie_arrays() {
        let raw = r#"[{"name":"session","value":"abc"},{"name":"pref","value":"on"}]"#;
        let out = normalize_cookie(Some(raw)).expect("cookie");
        assert_eq!(out, "session=abc; pref=on");
    }

    #[test]
    fn normalize_cookie_accepts_json_file_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cookie_file = dir.path().join("cookies.json");
        std::fs::write(
            &cookie_file,
            r#"{"cookies":[{"name":"sid","value":"123"},{"name":"token","value":"xyz"}]}"#,
        )
        .expect("write");

        let out = normalize_cookie(Some(cookie_file.to_string_lossy().as_ref())).expect("cookie");
        assert_eq!(out, "sid=123; token=xyz");
    }

    #[test]
    fn guess_fullsize_variants_removes_thumb_patterns() {
        let variants =
            guess_fullsize_variants("https://example.com/images/thumb/photo_small.jpg?w=320");
        assert!(
            variants.iter().any(|v| {
                v.contains("/images/photo_small.jpg") || v.contains("/images/thumb/photo.jpg")
            }),
            "variants={variants:?}"
        );
        assert!(
            variants
                .iter()
                .any(|v| !v.contains("?w=") && !v.contains("&w=")),
            "variants={variants:?}"
        );
    }

    #[test]
    fn extract_image_candidates_prefers_anchor_image_and_skips_avatar_marker() {
        let html = r#"
        <html><body>
          <a href="/full/image.jpg"><img src="/thumbs/image_tn.jpg" class="content" /></a>
          <img src="/avatars/user.jpg" class="avatar profile" />
        </body></html>
        "#;
        let doc = Html::parse_document(html);
        let out = extract_image_candidates(&doc, "https://example.com/forum");
        assert!(!out.is_empty());
        assert!(out.iter().any(|c| c
            .urls
            .first()
            .map(|v| v.contains("/full/image.jpg"))
            .unwrap_or(false)));
        assert!(out.iter().any(|c| c.skip_profile));
    }

    #[test]
    fn extract_image_candidates_skips_emoji_noise_images() {
        let html = r#"
        <html><body>
          <img src="/emoji/smile.png" class="emoji icon" width="20" height="20" />
        </body></html>
        "#;
        let doc = Html::parse_document(html);
        let out = extract_image_candidates(&doc, "https://example.com/forum");
        assert!(out.is_empty(), "candidates={out:?}");
    }

    #[test]
    fn guess_fullsize_variants_promotes_pinterest_originals_and_jpeg() {
        let variants = guess_fullsize_variants(
            "https://i.pinimg.com/564x/aa/bb/cc/example.webp?format=webp&foo=1",
        );
        assert!(
            variants
                .iter()
                .any(|value| value.contains("/originals/aa/bb/cc/example.webp")),
            "variants={variants:?}"
        );
        assert!(
            variants
                .iter()
                .any(|value| value.contains("example.jpg") || value.contains("format=jpg")),
            "variants={variants:?}"
        );
    }

    #[test]
    fn prefer_downloaded_variant_prefers_jpeg_when_sizes_are_close() {
        assert!(prefer_downloaded_variant(
            "https://i.pinimg.com/originals/aa/bb/cc/example.jpg",
            "image/jpeg",
            100_000,
            "https://i.pinimg.com/originals/aa/bb/cc/example.webp",
            "image/webp",
            104_000,
        ));
    }

    #[test]
    fn extract_image_candidates_skips_standalone_thumbnail_without_full_reference() {
        let html = r#"
        <html><body>
          <img src="/uploads/thumbs/trip-150x150.jpg" class="post-thumb thumbnail" width="150" height="150" />
        </body></html>
        "#;
        let doc = Html::parse_document(html);
        let out = extract_image_candidates(&doc, "https://example.com/forum/topic/1");
        assert!(out.is_empty(), "candidates={out:?}");
    }

    #[test]
    fn content_link_detection_covers_attachment_and_gallery_paths() {
        let html = r#"
        <html><body>
          <a class="thumb-link" href="/attachments/12345"><img src="/thumbs/pic.jpg" /></a>
          <a href="/gallery/trips/day-1">More photos</a>
        </body></html>
        "#;
        let doc = Html::parse_document(html);
        let (_next_links, content_links) =
            discover_links(&doc, "https://example.com/forum?page=2", true);
        assert!(
            content_links
                .iter()
                .any(|u| u.contains("/attachments/12345")),
            "content_links={content_links:?}"
        );
        assert!(
            content_links
                .iter()
                .any(|u| u.contains("/gallery/trips/day-1")),
            "content_links={content_links:?}"
        );
    }

    #[test]
    fn discover_links_includes_iframe_embed_sources() {
        let html = r#"
        <html><body>
          <iframe src="/embed/media?image=fullsize"></iframe>
        </body></html>
        "#;
        let doc = Html::parse_document(html);
        let (_next_links, content_links) =
            discover_links(&doc, "https://example.com/topic/123", true);
        assert!(
            content_links
                .iter()
                .any(|u| u.contains("/embed/media?image=fullsize")),
            "content_links={content_links:?}"
        );
    }

    #[test]
    fn extract_image_candidates_includes_iframe_image_assets() {
        let html = r#"
        <html><body>
          <iframe src="/embed/photo?id=77"></iframe>
        </body></html>
        "#;
        let doc = Html::parse_document(html);
        let out = extract_image_candidates(&doc, "https://example.com/topic/123");
        assert!(
            out.iter()
                .any(|c| c.urls.iter().any(|u| u.contains("/embed/photo?id=77"))),
            "candidates={out:?}"
        );
    }
}
