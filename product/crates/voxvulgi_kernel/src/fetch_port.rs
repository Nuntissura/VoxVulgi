//! WP-0367: the two ports the engine's image crawler calls for a Sourcebook-owned job (re-exported as voxvulgi_kernel::fetch).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Page,
    Picture,
}

/// One answer. `widget_marker`: a 2xx HTML answer holds a captcha widget marker outside `<title>`.
#[derive(Debug, Clone)]
pub struct FetchReply {
    pub status: u16,
    pub url: String,
    pub content_type: String,
    pub content_encoding: Option<String>,
    pub declared_len: Option<u64>,
    pub body: Vec<u8>,
    pub widget_marker: bool,
}

/// Why a Sourcebook job stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    RateLimited,
    Blocked,
    RedirectRefused,
    AddressRefused,
    ShortFile,
    DailyLimit,
    DiskLow,
    StoreConflict,
    NotSaved,
    Failed,
}

impl StopReason {
    /// The stop word (a job summary's `end_reason`).
    pub fn word(self) -> &'static str {
        match self {
            StopReason::RateLimited => "rate limited",
            StopReason::Blocked => "blocked",
            StopReason::RedirectRefused => "redirect refused",
            StopReason::AddressRefused => "address refused",
            StopReason::ShortFile => "short file",
            StopReason::DailyLimit => "daily limit",
            StopReason::DiskLow => "disk low",
            StopReason::StoreConflict => "store conflict",
            StopReason::NotSaved => "not saved",
            StopReason::Failed => "failed",
        }
    }
}

/// A stop: the reason, the host, when the host may be asked again, the rule and the sentence.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchStop {
    pub reason: StopReason,
    pub host: String,
    pub wake_at_ms: Option<i64>,
    pub rule: Option<String>,
    pub sentence: String,
}

/// Why one link is skipped while the crawl goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    HostRefused,
    AddressRefused,
    TooLarge,
    NotFound,
    NotAPicture,
    Unsuccessful,
    NotRegistered,
    RemovedByOperator,
}

impl SkipReason {
    pub fn word(self) -> &'static str {
        match self {
            SkipReason::HostRefused => "host refused",
            SkipReason::AddressRefused => "address refused",
            SkipReason::TooLarge => "too large",
            SkipReason::NotFound => "not found",
            SkipReason::NotAPicture => "not a picture",
            SkipReason::Unsuccessful => "unsuccessful answer",
            SkipReason::NotRegistered => "not registered",
            SkipReason::RemovedByOperator => "removed by the operator",
        }
    }
}

/// A port refusal: the job stops, or one link is skipped.
#[derive(Debug, Clone, PartialEq)]
pub enum FetchFailure {
    Stop(FetchStop),
    Skip { reason: SkipReason, sentence: String },
}

pub trait FetchPort: Send + Sync {
    fn client_name(&self) -> String;
    /// Takes the one Sourcebook job slot (waits; polls cancel every 250 ms). The engine calls it from run_image_batch_download_tracked, so every run path takes the slot.
    fn job_start(&self, job_id: &str, cancel: &dyn Fn() -> bool) -> Result<(), FetchFailure>;
    /// One GET: provider list, gate permit, guard, client name and fixed headers, no cookie, redirects in code, byte cap, refusal handling, challenge check.
    fn get(&self, job_id: &str, url: &str, kind: RequestKind, cancel: &dyn Fn() -> bool) -> Result<FetchReply, FetchFailure>;
    /// Whole-picture check and picture type of a picture body.
    fn check_picture(&self, reply: &FetchReply) -> Result<(), FetchFailure>;
    /// After every parsed HTML answer (pages and nested HTML in picture slots): the control-page rule for the first page, and 'blocked' when widget_marker is set and the page holds no picture and no link.
    fn page_seen(&self, job_id: &str, page_url: &str, pictures: usize, links: usize, first: bool, widget_marker: bool) -> Result<(), FetchFailure>;
    /// Releases the slot; writes sourcebook_fetch_job and, for a stop, sourcebook_fetch_stop. Called exactly once per job_start by the engine's exit guard, an unwinding panic included.
    fn job_end(&self, job_id: &str, stop: Option<&FetchStop>);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureStep {
    PartHalfWritten,
    PartWritten,
    SecondFindSaved,
    LineSaved,
    Placed,
    EngineRefused,
    EngineCommitted,
    RowsSaved,
    PartRemoved,
}

/// One picture the crawler hands to the capture port; `scrape_id` is the SHA-256 of `bytes`.
#[derive(Debug, Clone, Copy)]
pub struct CaptureInput<'a> {
    pub job_id: &'a str,
    pub source_id: &'a str,
    pub source_url: &'a str,
    pub page_link: &'a str,
    pub picture_link: &'a str,
    pub bytes: &'a [u8],
    pub scrape_id: &'a str,
    pub type_hint: &'a str,
}

/// What `place` did. SecondFind: the engine links the claimed identity to item_id as its S6 second find does.
#[derive(Debug, Clone, PartialEq)]
pub enum Captured {
    Placed { path: std::path::PathBuf, save_id: String },
    SecondFind { item_id: String },
    Skipped { reason: SkipReason, sentence: String },
    Stopped(FetchStop),
}

pub trait CapturePort: Send + Sync {
    /// Saves on, journal bound or adopted, the last start's capture check finished, create_dir_all(<data root>/.staging) succeeds and .staging is a folder whose permissions are not read-only (no probe file is written or removed; recheck N10), disk above the stop; else the FetchStop ('not saved' or 'disk low').
    fn ready(&self) -> Result<(), FetchStop>;
    /// The profile folder; a Sourcebook-mode Acquisition puts derived data under AppPaths::new(app_data()).
    fn app_data(&self) -> std::path::PathBuf;
    /// The Sourcebook data root (the store), canonicalised.
    fn store_root(&self) -> std::path::PathBuf;
    /// S1 to S5 (and S3's save and part removal for a known picture).
    fn place(&self, input: &CaptureInput<'_>) -> Result<Captured, String>;
    /// S7 and S8 after the engine's transaction committed.
    fn settle(&self, input: &CaptureInput<'_>, save_id: &str, item_id: &str) -> Result<(), String>;
    /// The engine refused: row stored ('stored, not registered'), part removed.
    fn refused(&self, input: &CaptureInput<'_>, save_id: &str, reason: &str) -> Result<(), String>;
    /// Test observer of the crash harness; production does nothing.
    fn observe(&self, step: CaptureStep);
    /// Job end: one checkpoint when the job wrote a fetch line.
    fn job_end(&self, job_id: &str) -> Result<(), String>;
}
