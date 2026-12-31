//! Sourcebook calendar edges (WP-0362, decision mt02-split): the command table and dispatch
//! (`commands`), the old-job event reader and import runs (`import`) and the notes reader and
//! refresh (`vault`), over the model in `voxvulgi_calendar` (which never depends on this crate).
//!
//! No engine, no journal, restore or sourcebook crate, no HTTP client, no network: the store only
//! through `voxvulgi_kernel::StorePort`, an old job's files only through `voxvulgi_adopt::JobFs`
//! with [`import::job_allowed_open`], the notes only through [`vault::VaultFs`] (no write method)
//! and the host only through `voxvulgi_calendar::CalendarHost`. The only file this crate replaces
//! is VoxVulgi's own notes-folder setting (`commands::save_notes_folder`).

pub mod commands;
mod grid;
mod range;
pub mod import;
pub mod vault;
mod timeline;
pub mod video_evidence;

pub use commands::{check_link, dispatch, notes_status, save_notes_folder, ChunkWriter, Saved, DESCRIPTORS, SAFE_MODE_SENTENCE};
