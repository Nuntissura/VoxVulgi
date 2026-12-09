//! Sourcebook walks and colours (WP-0363, VV-0363-TD-001 onward): what VoxVulgi measured of each
//! linked source's last finished check (`sb_walk`, decisions walk-measurement and
//! qualifying-test), the per-event cells computed from those walks (`sb_cell`, decision
//! cell-rule), the colour run that measures and computes them (decision colour-run), the three
//! reads and the four `sourcebook.depth.*` commands.
//!
//! No engine, no journal, no HTTP client, no network and no file work: the store only through
//! `voxvulgi_kernel::StorePort` (SELECT on the archiver tables, the conditional commit on
//! `sb_walk` and `sb_cell` only) and the engine's readers only through [`WalksHost`]. Nothing here
//! deletes a record. No age is computed anywhere.

pub mod agent;
pub mod archiver;
pub mod cells;
pub mod commands;
pub mod measure;
pub mod reads;
pub mod rows;
pub mod run;
pub mod schema;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use voxvulgi_annotations::PlanOutcome;
use voxvulgi_kernel::{CancelFlag, SbError, StorePort};

pub use agent::AGENT_DESCRIPTORS;
pub use archiver::{subscription_facts, ITEM_STATES_SQL, ITEM_STATES_TEXT_SQL, LIBRARY_STATUS_SQL, WALK_MEMBERS_SQL};
pub use cells::{event_cell, known_sources, known_sources_many, source_cell, window_of, EventWindow, KnownSource};
pub use commands::{dispatch, DESCRIPTORS};
pub use measure::{is_story, limit_proof, measure_source, measure_subscription, LimitProof, MemberFact, SubscriptionFacts};
pub use reads::{event_depth, out_of_reach, source_depths};
pub use rows::{cell_rows, plan_cells, plan_walks, walk_key, walk_rows, CellRow, SourceCell, WalkFacts, WalkRow, WALKS_COMMIT_SQL};
pub use run::{colour_pass, pending_run, request, ColourReport, Request, COMMAND, RUN_COLOURS};
pub use schema::WALK_SCHEMA;
pub use voxvulgi_calendar::{Gate, Progress, RunCtx, SaveResult};

/// What a colour run's work hands back: (report, trace counts), or (error, report so far).
pub type RunWork = Box<dyn FnOnce(&dyn WalksHost, &RunCtx) -> Result<(Value, Value), (SbError, Value)> + Send>;

/// The host side of the walks (interface.walks.host): the store, the save sequence, the trace,
/// ids, the request gate, whether saves are on, the engine's read-only readers and the run table.
pub trait WalksHost: Send + Sync {
    fn port(&self) -> &dyn StorePort;
    /// One save of the save sequence; `plan` reads fresh on every call (stale chunks planned again).
    fn save(&self, command: &str, op: &str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError>;
    /// One `sourcebook_colours` trace row (counts and times only).
    fn trace(&self, row: Value);
    /// `n` fresh UUID v4 strings.
    fn new_ids(&self, n: usize) -> Vec<String>;
    fn gate(&self) -> Gate;
    /// False while Sourcebook saves are off or the app is closing.
    fn saves_on(&self) -> bool;
    /// Every subscription of the four services, through the engine's four read functions.
    fn evidence(&self) -> Result<Vec<RefreshEvidence>, SbError>;
    /// The engine's desktop_latest_subscription_index_status.
    fn receipt(&self, subscription_id: &str) -> Result<Option<IndexReceipt>, SbError>;
    /// Media ids with an active removal from downloads (desktop_playlist_exclusion_page); empty for
    /// service image.
    fn removed(&self, service: &str, subscription_id: &str) -> Result<Vec<String>, SbError>;
    /// Starts `work` as a background run of `kind`; answers `{run_id}` at once.
    fn start_run(&self, kind: &'static str, run_id: String, input_hash: String, work: RunWork) -> Result<Value, SbError>;
}

/// One subscription's refresh evidence as the host maps the engine's readers (times of 0 or less
/// are None; `page_limit` only for image; the kind switches true except on Instagram;
/// `row_updated_ms` only for Instagram).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshEvidence {
    pub service: String,
    pub subscription_id: String,
    pub source_url: String,
    pub canonical_profile_id: Option<String>,
    pub active: bool,
    pub success_ms: Option<i64>,
    pub error_ms: Option<i64>,
    pub page_limit: Option<u64>,
    pub include_posts: bool,
    pub include_reels: bool,
    pub row_updated_ms: Option<i64>,
}

impl RefreshEvidence {
    /// The subscription as voxvulgi_subjects::sync::matching_subscriptions sees it (title empty).
    pub fn subscription_ref(&self) -> voxvulgi_subjects::SubscriptionRef {
        voxvulgi_subjects::SubscriptionRef {
            service: self.service.clone(),
            subscription_id: self.subscription_id.clone(),
            title: String::new(),
            source_url: self.source_url.clone(),
            canonical_profile_id: self.canonical_profile_id.clone(),
            active: self.active,
            last_checked_at_ms: self.success_ms,
        }
    }
}

/// The index receipt of a subscription's newest check (the engine's words; `held` = entries held
/// back without a date).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexReceipt {
    pub job_id: String,
    pub started_at_ms: Option<i64>,
    pub updated_at_ms: i64,
    pub phase: String,
    pub source_complete: bool,
    pub requested_limit: Option<u64>,
    pub effective_limit: Option<u64>,
    pub canary_only: bool,
    pub discovered: u64,
    pub held: u64,
}

/// The rule version stored on every walk and cell; a record with another version is computed again.
pub const RULE_VERSION: u32 = 1;
/// The window of an event: its first day to its last day plus these days.
pub const WINDOW_DAYS: i32 = voxvulgi_calendar::PLACE_WINDOW_DAYS;
pub const STORY_PREFIX: &str = "story:";
/// Entries of each bounded list of a walk; past that the walk is `over`.
pub const MAX_MISSING: usize = 2_000;
pub const MAX_SOURCES_PER_EVENT: usize = 128;
pub const CHUNK_WALKS: usize = 100;
pub const CHUNK_CELLS_FIRST: usize = 50;
pub const CHUNK_CELLS_MIN: usize = 10;
pub const CHUNK_CELLS_MAX: usize = 200;
pub const CELL_TARGET_HOLD_MS: u64 = 150;
pub const PAUSE_BETWEEN_CHUNKS_MS: u64 = 50;
pub const BUSY_RETRIES: u32 = 20;
/// Record keys a read request.
pub const READ_CHUNK: usize = 500;
/// Library ids a status request.
pub const MEMBER_READ_CHUNK: usize = 400;
pub const SETTLE_MS: i64 = 1_500;
pub const SETTLE_MAX_MS: i64 = 20_000;
pub const SETTLE_POLL_MS: u64 = 100;
pub const OPEN_COLOURS_EVERY_MS: i64 = 600_000;
pub const SWEEP_MAX: usize = 2_000;
pub const ALL_EVENTS_MAX: usize = 5_000;
pub const MAX_RUN_SUBJECTS: usize = 1_000;
pub const MAX_OUT_OF_REACH_LIST: usize = 2_000;
pub const REMOVAL_PAGE: usize = 500;
pub const MAX_REMOVAL_PAGES: usize = 40;
/// The throttle key of the first calendar page with "Who: Everyone".
pub const EVERYONE_KEY: &str = "everyone";

/// The default offset (Seoul, +540).
pub fn default_offset() -> i32 {
    voxvulgi_calendar::placement::default_offset()
}
