//! Sourcebook old job brought in (WP-0365, VV-0365-TD-001 onward): the job reader (`fs`, `job`,
//! `lists`), the preview and its report (`preview`), claims (`claims`), the capture and batch
//! records (`rows`) and their planners (`plans`), the repair rows, restore's planners (`restore`),
//! the "No event yet" shelf (`shelf`), the bring-in run driver behind [`run::AdoptHost`] (`run`)
//! and the command table with every command answer (`commands`).
//!
//! No engine, no journal, no restore or sourcebook crate, no HTTP client: the store only through
//! `voxvulgi_kernel::StorePort`, the job's files only through [`fs::JobFs`] (no write method) and
//! the host only through [`run::AdoptHost`]. Nothing here deletes a row; the only file this crate
//! removes is a `<scrape id>.part` of its own placement inside the Sourcebook store (through
//! `voxvulgi_handoff`).

pub mod claims;
pub mod commands;
pub mod fetched;
pub mod fetched_repair;
pub mod filing;
pub mod fs;
pub mod job;
pub mod lists;
pub mod plans;
pub mod preview;
pub mod restore;
pub mod rows;
pub mod run;
pub mod schema;
pub mod shelf;

#[cfg(test)]
pub(crate) mod test_support;

pub use claims::{canonical_json, claim_day, claims_json};
pub use commands::{
    approve_start, batches_answer, brought_in_answer, check_start, days_answer, page_answer, prepare_preview, preview_run, start_run, Approved, PreparedPreview,
    StartGate, StartRequest, DESCRIPTORS, RUN_ADOPT, RUN_PREVIEW,
};
pub use fetched::FETCH_SCHEMA;
pub use fs::{allowed_open, FileEntry, JobFs, RealFs};
pub use job::{resolve_job, JobLayout, Lane};
pub use lists::{read_list, read_roster, LedgerName, ListRow, ListStats, RosterAccount};
pub use plans::{plan_batch, plan_captures};
pub use preview::{kept_plan, listing_digest, run_preview, Plan, PlannedPicture, PreviewInput, Report};
pub use restore::{plan_restore_batches, plan_restore_captures, BatchRestoreCounts, CaptureRestoreCounts, FoldedBatch, FoldedCapture};
pub use rows::{batch_id_of, capture_id, captures_of_item, read_repair_rows, BatchRow, CaptureRow, RepairRows};
pub use run::{run_adopt, AdoptHost, AdoptReport, FailedPicture, Progress, RegisterAdopt, RegisterAnswer, RunCtx, SaveResult, StartInput};
pub use schema::ADOPT_SCHEMA;
pub use shelf::{plan_statements, shelf_days, shelf_page, ShelfCursor, ShelfPage, ShelfRequest, ShelfRow};

/// Pictures per chunk save.
pub const CHUNK_PICTURES: usize = 50;
/// Journal bytes per chunk save.
pub const CHUNK_JOURNAL_BYTES: usize = 262_144;
pub const PAUSE_BETWEEN_PICTURES_MS: u64 = 20;
pub const PAUSE_BETWEEN_CHUNKS_MS: u64 = 200;
/// A finished preview can be approved for this long (while its run record is kept).
pub const PREVIEW_APPROVABLE_MS: i64 = 3_600_000;
/// Names per problem list in a report.
pub const MAX_SAMPLE_NAMES: usize = 200;
pub const MAX_CLAIM_ROWS: usize = 8;
pub const MAX_CLAIMS_JSON: usize = 16_384;
pub const MAX_CLAIM_STRING: usize = 1_024;
/// A job with more pictures is refused before hashing.
pub const MAX_PICTURES: usize = 50_000;
/// Copies stop before leaving less than this free on the data folder's disk.
pub const FREE_SPACE_FLOOR: u64 = 25 * 1_000_000_000;
/// The estimate per picture to register (labelled an estimate).
pub const ESTIMATE_MS_PER_PICTURE: u64 = 1_200;
/// Book adds per save.
pub const BOOK_CHUNK: usize = 200;
/// The job format this version reads.
pub const FORMAT: &str = "scrape job lists v1";

/// True for 64 lowercase hex characters (scrape, capture and batch ids).
pub fn is_hex64(text: &str) -> bool {
    voxvulgi_handoff::is_scrape_id(text)
}
