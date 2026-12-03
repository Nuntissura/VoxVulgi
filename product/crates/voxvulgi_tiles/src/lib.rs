//! Sourcebook gallery tile cache (WP-0357, VV-0357-TD-011 to TD-020).
//!
//! The crate names no engine type and has no third-party dependency. The desktop shell resolves
//! a library item to a [`TileSource`] and hands the crate paths and numbers only; free space and
//! trace output are callbacks the shell supplies. Nothing here touches a database.

mod cache;
mod disk;
mod fnv;
mod generate;
mod index;
mod jpeg_header;
mod key;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub use cache::TileCache;
pub use fnv::{fnv1a32, fnv1a32_hex};
pub use generate::{ffmpeg_args, ffmpeg_input_path, FfmpegGenerator, Generated, TileGenerator, TileMethod, CREATE_NO_WINDOW};
pub use jpeg_header::{jpeg_width, lowres_factor};
pub use key::{valid_item_id, valid_version, KeyError, Tier, TileKey};

/// Free bytes on the volume holding a folder; `None` when unknown. Supplied by the shell.
pub type FreeSpaceFn = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;
/// Receives every [`TileEvent`]; the shell turns them into diagnostics trace rows.
pub type TraceFn = Arc<dyn Fn(TileEvent) + Send + Sync>;
/// Resolves an item to its tile source; runs on a tile worker thread, never on the caller.
pub type ResolveFn = Box<dyn FnOnce() -> Resolution + Send>;
/// Receives the outcome of one request exactly once.
pub type DoneFn = Box<dyn FnOnce(TileOutcome) + Send>;

#[derive(Clone, Debug)]
pub struct TileConfig {
    pub root: PathBuf,
    pub ffmpeg: PathBuf,
    pub cap_bytes: u64,
    pub evict_to_bytes: u64,
    pub min_free_bytes: u64,
    pub view_workers: usize,
    pub ahead_workers: usize,
    pub ahead_per_second: u32,
    pub queue_capacity: usize,
    pub ffmpeg_timeout: Duration,
}

impl TileConfig {
    /// The budgets of plan Appendix E row "Tiles" (lead decision 6).
    pub fn new(root: PathBuf, ffmpeg: PathBuf) -> Self {
        Self {
            root,
            ffmpeg,
            cap_bytes: 5_000_000_000,
            evict_to_bytes: 4_500_000_000,
            min_free_bytes: 20_000_000_000,
            view_workers: 2,
            ahead_workers: 1,
            ahead_per_second: 5,
            queue_capacity: 256,
            ffmpeg_timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Priority {
    View,
    Ahead,
}

impl Priority {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "view" => Some(Self::View),
            "ahead" => Some(Self::Ahead),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Ahead => "ahead",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TileSource {
    /// An existing readable thumbnail of at most 480 px, copied as it is.
    Copy(PathBuf),
    /// The media file itself, decoded by the generator.
    Media { path: PathBuf, seek_seconds: f64, still_jpeg: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Resolution {
    /// The source and the version (fnv1a32 of the item's media path) it belongs to.
    Source(TileSource, String),
    UnknownItem,
    NoMedia,
    OutsideProfile,
    /// The item could not be read (for example a store error).
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileKind {
    Hit,
    Generated,
    Copied,
    Uncached,
}

impl TileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hit => "hit",
            Self::Generated => "generated",
            Self::Copied => "copied",
            Self::Uncached => "uncached",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotFoundReason {
    UnknownItem,
    NoMedia,
    OutsideProfile,
}

impl NotFoundReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownItem => "unknown_item",
            Self::NoMedia => "no_media",
            Self::OutsideProfile => "outside_profile",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TileOutcome {
    Ready { bytes: Vec<u8>, kind: TileKind },
    NotFound(NotFoundReason),
    Failed(String),
    Busy,
    ShuttingDown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CounterSnapshot {
    pub hit: u64,
    pub generated: u64,
    pub copied: u64,
    pub uncached: u64,
    pub no_media: u64,
    pub failed: u64,
    pub busy: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TileEvent {
    Ready {
        item_id: String,
        tier: Tier,
        priority: Priority,
        requested_at_ms: u64,
        started_at_ms: u64,
        ready_at_ms: u64,
        source: TileMethod,
        bytes: u64,
        written: bool,
    },
    Failed { item_id: String, tier: Tier, reason: String },
    Summary {
        counters: CounterSnapshot,
        queue_depth: usize,
        in_progress: usize,
        used_bytes: u64,
        tile_count: u64,
        writing_paused: bool,
    },
    Evicted { removed_files: u64, removed_bytes: u64, used_bytes_after: u64 },
    WritesPaused { free_bytes: Option<u64>, min_free_bytes: u64, dir_available: bool },
    WritesResumed { free_bytes: Option<u64>, min_free_bytes: u64, dir_available: bool },
}

/// The crate's part of the interface's `TileCacheStatus`; the shell adds the default folder.
#[derive(Clone, Debug, PartialEq)]
pub struct TileCacheStatus {
    pub current_dir: PathBuf,
    pub exists: bool,
    pub cap_bytes: u64,
    pub used_bytes: u64,
    pub tile_count: u64,
    pub index_ready: bool,
    pub free_bytes: Option<u64>,
    pub min_free_bytes: u64,
    pub writing_paused: bool,
    pub counters: CounterSnapshot,
    pub queue_depth: usize,
    pub in_progress: usize,
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}
