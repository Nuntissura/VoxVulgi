//! Sourcebook restore (WP-0364, VV-0364-TD-011 to TD-020): path normalisation, the identity
//! ladder, the restore run (preview first, fill only, stop at damage, repeatable), the removal
//! check and the picture-hashing driver.
//!
//! Everything reaches the store through `voxvulgi_kernel::StorePort` and the host through the
//! traits below (`Saver`: the host's save sequence; `Registrar`: register-by-hash;
//! `PictureSource`: pictures lacking a hash). No engine, no lock of its own; file reads happen
//! with no lock held (VV-DBRUNTIME-003).

pub mod hashing;
pub mod ladder;
pub mod ladder_adopt;
pub mod ladder_calendar;
pub mod ladder_subjects;
pub mod ladder_tags;
pub mod paths;
pub mod removed;
pub mod report;
pub mod run;
pub mod schedule;

use std::path::{Path, PathBuf};

use serde::Serialize;
use voxvulgi_annotations::{PlanOutcome, SaveContext};
use voxvulgi_kernel::{CancelFlag, SbError, StorePort};

pub use hashing::{run_picture_hashing, write_hashes, HashLimits, HashReport};
pub use ladder::{read_identities, Rung};
pub use ladder_tags::{map_tags, MappedTag, TagMapping, TagRung};
pub use paths::{apply_prefixes, normalise_path, PathPrefix, MAX_PATH_PREFIXES};
pub use removed::{read_upkeep, run_removed_check, wanted_removed, RemovedMode, RemovedReport, Upkeep, DAILY_MAX_IDS, DAILY_MAX_STORE_MS, SHUTDOWN_MAX_MS};
pub use report::{BatchCounts, CaptureCounts, KindCounts, RestoreReport, KINDS, SUBJECT_KINDS, SUBJECT_NOTES, TAG_KINDS};
pub use run::{damage_report, run_restore, validate_input, RestoreInput, ValidInput, MAX_SOURCE_BYTES};

/// What one save of the host's save sequence did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SaveSummary {
    pub applied: bool,
    pub seqs: Vec<u64>,
    pub retries: u32,
}

/// The host's save sequence (plan outside any lock; journal append and conditional commit under
/// the save gate; stale chunks planned again at most 3 times, then STORE_CONFLICT). `plan` reads
/// fresh on every call.
pub trait Saver: Send + Sync {
    fn save(
        &self, command: &'static str, items: usize, cancel: &CancelFlag,
        plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>,
    ) -> Result<SaveSummary, SbError>;
}

/// register_by_hash for one file already at its scrape-id name; answers the library item id.
pub trait Registrar: Send + Sync {
    fn register(&self, path: &Path, sha256: &str, size: u64) -> Result<String, SbError>;
}

/// Available pictures (the gallery kind rule) without an `sb_item.hash`, by item id after
/// `after`, at most `limit`: `(item id, media path)`.
pub trait PictureSource: Send + Sync {
    fn pictures_without_hash(&self, after: Option<&str>, limit: usize) -> Result<Vec<(String, String)>, SbError>;
}

pub struct Env<'a> {
    pub port: &'a dyn StorePort,
    pub saver: &'a dyn Saver,
    pub registrar: &'a dyn Registrar,
    pub pictures: &'a dyn PictureSource,
    /// Set on isolated proof profiles: files outside it are never read.
    pub isolated_root: Option<PathBuf>,
    /// WP-0362 (VV-0362-TD-038): this profile's Sourcebook data root, whose
    /// `attachments/<3 hex>/<scrape id>.<type>` files a restore copies from the pictures folder when
    /// missing; None (tests without attachments) checks and copies no attachment file.
    pub data_root: Option<PathBuf>,
    pub now_ms: &'a dyn Fn() -> i64,
    /// WP-0361 (VV-0361-TD-027): after a run that wrote anything (never after a preview), the
    /// mapped subject ids whose books the host syncs (a `book_sync` run).
    pub after_run: &'a dyn Fn(&[String]),
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
}

/// The actor of a save: restore chunks are `restore`, upkeep and hashing `voxvulgi`.
pub fn actor_for(command: &str) -> &'static str {
    if command.starts_with("sourcebook.restore") { "restore" } else { "voxvulgi" }
}

/// 64 random bits from the standard library's randomly keyed hasher (no random crate here).
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    hasher.write_u128(nanos);
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    hasher.finish()
}

/// A UUID version 4 (save ids and the per-chunk operation ids of a run).
pub fn new_uuid_v4() -> String {
    let hex = format!("{:016x}{:016x}", random_u64(), random_u64());
    let b = hex.as_bytes();
    let variant = b"89ab"[(b[16] as usize) % 4] as char;
    format!("{}-{}-4{}-{}{}-{}", &hex[0..8], &hex[8..12], &hex[13..16], variant, &hex[17..20], &hex[20..32])
}

/// A fresh save context: new save and operation ids per chunk (lead decision restore-journaling).
pub(crate) fn fresh_context(command: &str, now_ms: i64) -> SaveContext {
    SaveContext {
        save_id: new_uuid_v4(),
        op_id: new_uuid_v4(),
        op_hash: format!("{:016x}{:016x}{:016x}{:016x}", random_u64(), random_u64(), random_u64(), random_u64()),
        actor: actor_for(command).to_owned(),
        actor_verified: true,
        at_ms: now_ms,
    }
}

/// True when `path` lies inside `root` (both normalised; whole components).
pub(crate) fn inside(root: &Path, path: &str) -> bool {
    let root = normalise_path(&root.to_string_lossy());
    let path = normalise_path(path);
    !root.is_empty() && (path == root || (path.starts_with(&root) && path[root.len()..].starts_with('\\')))
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests {
    use super::*;
    use voxvulgi_kernel::{OperationId, SaveId};

    #[test]
    fn wp0364_ids_are_uuid_v4_and_differ() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            let id = new_uuid_v4();
            assert!(SaveId::try_from(id.as_str()).is_ok(), "{id}");
            assert!(OperationId::try_from(id.as_str()).is_ok());
            assert!(seen.insert(id));
        }
        let ctx = fresh_context("sourcebook.restore.run", 5);
        assert_eq!((ctx.actor.as_str(), ctx.op_hash.len(), ctx.at_ms), ("restore", 64, 5));
        assert_eq!(fresh_context("sourcebook.removed.check", 1).actor, "voxvulgi");
    }

    #[test]
    fn wp0364_inside_compares_normalised_components() {
        let root = Path::new(r"\\?\Q:\profiles\a");
        assert!(inside(root, r"q:/profiles/a/media/x.jpg"));
        assert!(inside(root, r"Q:\profiles\a"));
        assert!(!inside(root, r"Q:\profiles\ab\x.jpg"));
        assert!(!inside(root, r"Q:\other\x.jpg"));
    }
}
