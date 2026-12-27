//! Sourcebook page reading (WP-0373 MT-03, VV-0373-TD-010, TD-012, TD-014): `sourcebook.page.read`
//! with its cache (`sb_page`) and visit rows (`sb_visit`), the operator's pause of all Sourcebook
//! fetching and its state. `voxvulgi_toolbox` lists these commands and passes them here.
//!
//! No engine, no network client, no file work: a page is requested only through the fetch port
//! the host hands in ([`Tools`]) and read by the engine function it hands in. Nothing here deletes
//! a row; none of its rows is journaled.

pub mod decode;
pub mod page;
pub mod pause;

#[cfg(test)]
#[path = "../tests/unit/pages.rs"]
mod tests;

use serde_json::Value;
use voxvulgi_kernel::fetch::{FetchPort, PageContent};
use voxvulgi_kernel::{CancelFlag, SbError, StorePort};

pub const PAGE_READ: &str = "sourcebook.page.read";
pub const FETCH_PAUSE: &str = "sourcebook.fetch.pause";
pub const FETCH_LIVE: &str = "sourcebook.fetch.live";
pub const FETCH_STATE: &str = "sourcebook.fetch.state";

/// `sb_page`: the page cache, one row per normalised page link, record key its page key.
pub const PAGE_TABLE: &str = "DEFINE TABLE IF NOT EXISTS sb_page TYPE NORMAL SCHEMALESS PERMISSIONS NONE;";
/// `sb_visit`: one row per tool call that sent a request, record key its visit id.
pub const VISIT_TABLE: &str = "DEFINE TABLE IF NOT EXISTS sb_visit TYPE NORMAL SCHEMALESS PERMISSIONS NONE;";
/// The index on `sb_fetched.picture_link` (the capture table of `voxvulgi_adopt`): whether a
/// picture link was captured before is answered without a scan.
pub const FETCHED_LINK_INDEX: &str = "DEFINE INDEX IF NOT EXISTS idx_sb_fetched_link ON sb_fetched FIELDS picture_link;";

/// What the host hands the toolbox for the tools that request: the installed fetch port (none on
/// a profile without one), the engine's page reader (`image_batch::page_pictures`), the host's
/// diagnostics trace (`(event, details)`; never a link, a page text or a key), the host's check
/// before a request leaves (normal mode and saves on, as `sourcebook.fetch.start` asks) and the
/// pause flag the host keeps for its capabilities.
#[derive(Clone, Copy)]
pub struct Tools<'a> {
    pub fetch: Option<&'a dyn FetchPort>,
    pub extract: fn(&str, &str) -> PageContent,
    pub trace: &'a (dyn Fn(&str, Value) + Sync),
    pub ready: &'a (dyn Fn() -> Result<(), SbError> + Sync),
    pub paused: Option<&'a pause::PauseSeen>,
}

fn no_content(_: &str, _: &str) -> PageContent {
    PageContent::default()
}

fn no_trace(_: &str, _: Value) {}

fn ready() -> Result<(), SbError> {
    Ok(())
}

impl Tools<'_> {
    /// No fetch port, no page reader, no trace, no check and no kept flag (the lists and `source.add` need none).
    pub const NONE: Tools<'static> = Tools { fetch: None, extract: no_content, trace: &no_trace, ready: &ready, paused: None };
}

/// The trace row of a request that left for a site while its record could not be stored: the site
/// key, the page key (a hash), the outcome word, the requests that left and the store's error code.
pub const RECORD_LOST: &str = "sourcebook_page_record_lost";
/// The trace row of every page read that sent a request: the site key, the page key (a hash), the
/// outcome word, the requests that left, the status of the answer and whether a verified seat asked.
pub const PAGE_READ_ROW: &str = "sourcebook_page_read";

/// Who asks: the name and whether it is a verified seat's, whether the call comes from the
/// operator's own window, and the host's maker of fresh ids (UUID v4).
pub struct Asker<'a> {
    pub actor: &'a str,
    pub verified: bool,
    pub window: bool,
    pub new_id: &'a dyn Fn() -> String,
}

/// True for a command of this crate.
pub fn serves(command: &str) -> bool {
    [PAGE_READ, FETCH_PAUSE, FETCH_STATE, FETCH_LIVE].contains(&command)
}

/// Serves one command of this crate at a given time.
pub fn dispatch_at(port: &dyn StorePort, asker: &Asker<'_>, command: &str, input: &Value, cancel: &CancelFlag, now_ms: i64, tools: &Tools<'_>) -> Result<Value, SbError> {
    match command {
        PAGE_READ => page::read(port, asker, input, cancel, tools, now_ms, &page::Limits::DEFAULT),
        FETCH_PAUSE => pause::fetch_pause(port, asker, input, now_ms, tools.paused),
        FETCH_LIVE => pause::fetch_live(port, asker, input, now_ms),
        FETCH_STATE => pause::fetch_state(port, asker),
        _ => Err(SbError::invalid_input("Unknown Sourcebook command.")),
    }
}
