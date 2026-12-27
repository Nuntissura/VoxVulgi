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
    /// WP-0373: the operator paused Sourcebook fetching.
    Paused,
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
            StopReason::Paused => "paused",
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
    fn set_site_pace(&self, _site_key: &str, _page_gap_ms: u64, _picture_gap_ms: u64, _slow_down_ms: u64, _blocked_ms: u64, _set_by: &str) -> Result<serde_json::Value, crate::SbError> {
        Err(crate::SbError::new(crate::ErrorCode::NotPermitted, "Site pacing is unavailable on this profile."))
    }
    fn client_name(&self) -> String;
    fn picture_get(&self, job: &str, url: &str, cancel: &dyn Fn() -> bool) -> (Result<FetchReply, FetchFailure>, bool) {
        (self.get(job, url, RequestKind::Picture, cancel), true)
    }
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
    /// WP-0373: one page for `sourcebook.page.read`, by the rules of `get` for a page and without a job. Before each request (each hop of a redirect on the site) the read waits at most `turn_wait_ms` for its turn at the host; `cancel` ends a wait at once. The default (a port that reads no single page) answers the stop failed with no request.
    fn read_page(&self, url: &str, turn_wait_ms: u64, cancel: &dyn Fn() -> bool) -> PageRead {
        let _ = (url, turn_wait_ms, cancel);
        PageRead { result: Err(FetchFailure::Stop(FetchStop { reason: StopReason::Failed, host: String::new(), wake_at_ms: None, rule: None, sentence: "This profile reads no single page.".into() })), requests: 0, status: None, waited_out: false }
    }
}

/// WP-0373: what one single-page read did. `requests`: the GETs that left for a site (redirect hops included; 0 when a rule refused before any request). `status`: the status of an answer that stopped the read. `waited_out`: the read gave up because its turn at the host did not come within the turn wait.
#[derive(Debug, Clone)]
pub struct PageRead {
    pub result: Result<FetchReply, FetchFailure>,
    pub requests: u32,
    pub status: Option<u16>,
    pub waited_out: bool,
}

/// WP-0373: one picture of a page as the engine's picture-link extractors read it. `picture_link` is the page's own link, `full_size_link` the best larger guess when a rule gives another link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PagePicture {
    pub picture_link: String,
    pub full_size_link: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub alt: String,
}

/// WP-0373: one outbound link of a page with its text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageLink {
    pub url: String,
    pub text: String,
}

/// WP-0373: what one HTML page holds (the engine's `image_batch::page_pictures`); every link is absolute, http or https, without a fragment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageContent {
    pub title: String,
    pub pictures: Vec<PagePicture>,
    pub links: Vec<PageLink>,
    pub next_link: Option<String>,
}

/// WP-0373: the words of the fetch client's stop sentence for a redirect to another host; the page read tells that redirect from the other refused redirects by them.
pub const REDIRECT_OTHER_HOST: &str = "answered a redirect to another host";

/// WP-0373 (VV-0373-TD-014): the operator's pause of every Sourcebook request is the flag `paused` of `sb_meta:fetch_pause` (not journaled). The row also holds who set it last (`actor`, `verified`, `updated_at_ms`).
pub const PAUSE_KEY: &str = "fetch_pause";
pub const LIVE_KEY: &str = "fetch_live";
pub const LIVE_READ_SQL: &str = "SELECT enabled FROM type::record('sb_meta', $key) WHERE enabled != NONE;";

pub fn live_enabled(port: &dyn crate::StorePort) -> Result<bool, crate::SbError> {
    let rows = port.read(LIVE_READ_SQL, serde_json::json!({"key": LIVE_KEY}))?;
    Ok(rows.last().and_then(|v| v.as_array()).and_then(|v| v.first()).is_some_and(|row| row["enabled"] == true))
}
pub const PAUSE_READ_SQL: &str = "SELECT paused, actor, verified, updated_at_ms FROM type::record('sb_meta', $key) WHERE paused != NONE;";
/// The refusal while the pause is on.
pub const PAUSED: &str = "Sourcebook fetching is paused.";

/// True while the operator's pause is on.
pub fn fetch_paused(port: &dyn crate::StorePort) -> Result<bool, crate::StoreError> {
    let results = port.read(PAUSE_READ_SQL, serde_json::json!({"key": PAUSE_KEY}))?;
    Ok(results.last().and_then(|rows| rows.as_array()).and_then(|rows| rows.first()).is_some_and(|row| row["paused"] == true))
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
    pub subject_id: Option<&'a str>, pub event_id: Option<&'a str>,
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
    fn measure_picture(&self, _item: &mut serde_json::Value, _bytes: &[u8]) {}
    fn picture_budget(&self, _run: &serde_json::Value) -> Result<(), String> {
        Err("Explicit pictures are unavailable.".into())
    }
    fn picture_sent(&self, _run: &serde_json::Value) -> Result<(), String> {
        Err("Explicit pictures are unavailable.".into())
    }
    fn picture_update(&self, _run: &serde_json::Value, _items: &mut serde_json::Value, _index: usize) -> Result<(), String> {
        Err("Explicit pictures are unavailable.".into())
    }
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
