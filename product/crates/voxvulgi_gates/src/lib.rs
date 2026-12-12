//! Sourcebook fetch gates (WP-0367, VV-0367-TD-002): the address guard (asset address_guard) wired into a ureq
//! resolver, the pacing gate (asset host_pacing_gate) in front of every Sourcebook request, the client name and
//! headers, URL rules and host keys, the eight fixes, the one Sourcebook job slot, `sb_host` and `sb_image_source`
//! and the start command's descriptor. It never names the engine; the engine sees only `voxvulgi_kernel::fetch`.

pub mod challenge;
pub mod client;
pub mod commands;
pub mod fetcher;
pub mod fixtures;
pub mod guard;
pub mod pace;
pub mod picture;
pub mod rules;
pub mod schema;
pub mod slot;

pub use client::build_agent;
pub use commands::DESCRIPTORS;
pub use fetcher::Fetcher;
pub use fixtures::parse_fixture_origins;
pub use guard::{AddressPolicy, GuardedResolver};
pub use rules::host_key;
pub use schema::GATE_SCHEMA;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// interface.limits: byte caps.
pub const PAGE_BYTES: u64 = 8_388_608;
pub const PICTURE_BYTES: u64 = 67_108_864;
pub const NESTED_HTML_BYTES: u64 = 2_097_152;
/// Redirect hops per request.
pub const REDIRECT_HOPS: usize = 5;
/// Answers one name lookup may give.
pub const DNS_ANSWERS: usize = 16;
/// Free bytes the data folder's disk and the database folder's disk must keep.
pub const DATA_DISK_STOP: u64 = 25_000_000_000;
pub const DB_DISK_STOP: u64 = 20_000_000_000;
/// Longest start URL in bytes.
pub const MAX_START_URL: usize = 2_048;

/// `VoxVulgi/<app version> (personal archive)` (decision client-name).
pub fn client_name(app_version: &str) -> String {
    format!("VoxVulgi/{app_version} (personal archive)")
}

/// What the host gives the Fetcher (decision limits: free space comes from the host's bounded call).
#[derive(Clone)]
pub struct FetchConfig {
    pub app_version: String,
    pub fixture_origins: Vec<SocketAddr>,
    pub data_root: PathBuf,
    pub db_root: PathBuf,
    pub free_bytes: Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>,
}

/// A checked start URL: the url-crate serialisation without fragment, and its host key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartCheck {
    pub url: String,
    pub host_key: String,
}
