//! Sourcebook calendar (WP-0362, VV-0362-TD-001 onward): events (`sb_event`, `sb_event_origin`,
//! `sb_event_subject`), placements (`sb_placement`), attachments (`sb_attachment`), old-job event
//! imports (`sb_cal_import`) and notes matches (`sb_vault_link`): their rows (`rows`), write plans
//! (`plans`) and chunked saves (`saves`), the quick-add parser (`parse`), placement by date and attach
//! from batch (`placement`), "No event yet" (`shelf`), the calendar reads (`reads`), attachment files
//! (`attach`), the repair read-back (`repair`), restore's planners (`restore`) and the schema
//! (`schema`). The command table, the old-job reader and the notes reader are in
//! `voxvulgi_calendar_io` (decision mt02-split), which depends on this crate, never the reverse.
//!
//! No engine, no journal, restore or sourcebook crate, no HTTP client, no network: the store only
//! through `voxvulgi_kernel::StorePort` and the host only through [`CalendarHost`]. Nothing here deletes a row; the only files this crate
//! removes are its own `.staging/attach-<upload id>.part` names. No age is computed anywhere.

pub mod attach;
pub mod parse;
pub mod placement;
pub mod plans;
pub mod reads;
pub mod repair;
pub mod restore;
pub mod rows;
pub mod saves;
pub mod schema;
pub mod shelf;
mod sources;

#[cfg(test)]
pub(crate) mod test_support;

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;
use voxvulgi_annotations::{ItemIdentity, PlanOutcome};
use voxvulgi_kernel::{CancelFlag, SbError, StorePort};

pub use parse::{parse_line, ParseAnswer, ParseInput};
pub use rows::{AttachmentRow, EventRow, EventSubjectRow, ImportRow, OriginRow, PlacementRow, SubjectNames, VaultLinkRow};
pub use schema::CALENDAR_SCHEMA;
pub use voxvulgi_adopt::{Progress, RunCtx, SaveResult};
pub use voxvulgi_kernel::when::{DayBounds, Precision, When};

/// What a run's work hands back: (report, trace counts), or (error, report so far).
pub type RunWork = Box<dyn FnOnce(&dyn CalendarHost, &RunCtx) -> Result<(Value, Value), (SbError, Value)> + Send>;

/// What the host knows about a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    pub safe_mode: bool,
    /// The operator's installed profile (not an isolated `--agent-headless` profile).
    pub installed: bool,
    /// The request came from the window.
    pub from_window: bool,
    pub actor: String,
    pub actor_verified: bool,
    pub now_ms: i64,
}

/// The host side of the calendar (VV-0362-TD-045): the store, the save sequence, the trace, the
/// folders, ids, library identities and titles, the run table and the request gate.
pub trait CalendarHost: Send + Sync {
    fn port(&self) -> &dyn StorePort;
    /// One save of the save sequence; `plan` reads fresh on every call (stale chunks planned again).
    fn save(&self, command: &str, op: &str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError>;
    /// One `sourcebook_calendar` trace row (counts only: no names, paths, links or titles).
    fn trace(&self, row: Value);
    /// The Sourcebook data folder.
    fn data_root(&self) -> PathBuf;
    /// The app data folder (`config/sourcebook_notes_dir.txt` lives under it).
    fn app_data(&self) -> PathBuf;
    /// `n` fresh UUID v4 strings.
    fn new_ids(&self, n: usize) -> Vec<String>;
    /// The library identities of existing items (missing ids are left out).
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError>;
    /// The archiver titles of library items (read outside any lock, chunks of 200).
    fn titles(&self, ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError>;
    /// Starts `work` as a background run of `kind`; answers `{run_id}` at once.
    fn start_run(&self, kind: &'static str, run_id: String, input_hash: String, work: RunWork) -> Result<Value, SbError>;
    fn gate(&self) -> Gate;
    /// Colours may have changed (WP-0363): subjects to measure (`measure`) or compute, saved events.
    fn depth_changed(&self, _subjects: &[String], _events: &[String], _measure: bool) {}
}

/// Events a save (import).
pub const CHUNK_EVENTS: usize = 50;
/// Placements, bulk confirms, retire and merge changes a save (placements: at most).
pub const CHUNK_ROWS: usize = 200;
/// Placements of a placement path's first save (D11: 200 held the gate 293 ms on profile S).
pub const PLACE_CHUNK_FIRST: usize = 100;
/// Placements a save at least.
pub const PLACE_CHUNK_MIN: usize = 25;
/// The hold each next placement save is sized for (the gate's budget is 250 ms).
pub const PLACE_TARGET_HOLD_MS: u64 = 150;
/// Notes events a save.
pub const CHUNK_VAULT: usize = 100;
/// Journal bytes a save.
pub const CHUNK_JOURNAL_BYTES: usize = 262_144;
pub const PAUSE_BETWEEN_CHUNKS_MS: u64 = 50;
pub const MAX_LINE_CHARS: usize = 200;
pub const MAX_NAME_CHARS: usize = 200;
pub const MAX_OTHER_NAMES: usize = 16;
pub const MAX_OTHER_NAME_CHARS: usize = 120;
pub const MAX_PLACE_CHARS: usize = 200;
pub const MAX_RAW_JSON: usize = 32_768;
pub const MAX_RAW_STRING: usize = 2_048;
pub const MAX_ATTACHMENTS: usize = 20;
pub const MAX_LINK_CHARS: usize = 2_048;
pub const MAX_PICTURE_BYTES: u64 = 10_485_760;
pub const PART_BYTES: usize = 65_536;
/// The largest upload part (D16): its base64 (128,000 characters) and the request fit the bridge's
/// 128 KiB `/agent/command` body.
pub const MAX_UPLOAD_PART_BYTES: usize = 96_000;
pub const MAX_PARTS: u32 = 160;
pub const STAGING_TTL_MS: i64 = 3_600_000;
pub const PLACE_WINDOW_DAYS: i32 = 2;
pub const APPROXIMATE_DAYS: i32 = voxvulgi_kernel::when::APPROXIMATE_DAYS;
pub const NEAREST_BEFORE_DAYS: i32 = 7;
pub const NEAREST_AFTER_DAYS: i32 = 2;
pub const MAX_PLACE_IDS: usize = 2_000;
pub const MAX_FILTER_ITEMS: usize = 20_000;
pub const MAX_BOOK_ITEMS: usize = 20_000;
pub const PAGE_MAX: usize = 100;
pub const PAGE_DEFAULT: usize = 50;
pub const TILES_PER_ROW: usize = 4;
pub const MAX_STRIP_YEARS: usize = 30;
pub const OPEN_SYNC_EVERY_MS: i64 = 600_000;
pub const PREVIEW_APPROVABLE_MS: i64 = 3_600_000;
pub const IMPORT_MAX_ROWS: usize = 5_000;
pub const MAX_LIST_LINE: usize = 65_536;
pub const VAULT_MAX_FILE: u64 = 16_777_216;
pub const VAULT_MAX_LINES: usize = 20_000;
pub const MAX_RETIRE_CHANGES: usize = 20_000;
/// Operator question 1, settled with its default (lead decision lead-confirm): one constant.
pub const DEFAULT_ZONE: &str = "Asia/Seoul";
/// Operator question 2, settled with its default: a date in a title never places an item.
pub const PLACE_BY_TITLE_DATE: bool = false;

/// The kind words of an event (decision event-model; `award_show` by lead decision s0-gaps).
pub const KINDS: [&str; 18] = [
    "fansign", "music_show", "concert", "festival", "fan_meeting", "airport", "broadcast", "live", "release", "social_post", "press", "birthday", "school",
    "sports", "pictures", "award_show", "brand_event", "other",
];

/// True for 64 lowercase hex characters (event, import, attachment and scrape ids).
pub fn is_hex64(text: &str) -> bool {
    voxvulgi_handoff::is_scrape_id(text)
}

/// SHA-256 hex of `text`.
pub fn sha_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(text.as_bytes()))
}
