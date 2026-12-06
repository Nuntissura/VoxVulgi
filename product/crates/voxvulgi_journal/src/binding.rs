//! Store binding of the safety copy (VV-0364-TD-007; WP-0362 MT-01 S2, decisions split-first and
//! mt01-split), moved as it was from the host's `binding.rs`: the binding state, the foreign
//! sentence, the `sb_meta:store` statements, the row and value-line scans and `decide`. Only the
//! store port and the journal are used; `ensure_store_id` (it needs the host's uuid) and every
//! function taking the host stay in the host, which re-exports this module.

use serde::Serialize;
use voxvulgi_kernel::store_ext::{count_of, no_params};
use voxvulgi_kernel::{SbError, StorePort};

use crate::Journal;

/// VV-0364-POLICY-031.
pub const FOREIGN_REASON: &str = "This safety copy belongs to another library. Start a new safety copy; then you can restore from the old folder.";
/// A tail this large is never read in full to look for value lines; such a copy has saves.
pub const SCAN_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Binding {
    /// "bound", "adopted", "foreign" or "unavailable".
    pub state: &'static str,
    pub store_id: Option<String>,
}

pub const STORE_READ_SQL: &str = "SELECT VALUE store_id FROM ONLY type::record('sb_meta', 'store');";
pub const STORE_WRITE_SQL: &str = "UPSERT type::record('sb_meta', 'store') MERGE {store_id: $id, created_at_ms: $at} RETURN NONE;";

pub fn has_rows(port: &dyn StorePort) -> Result<bool, SbError> {
    Ok(count_of(port, "SELECT count() FROM sb_item GROUP ALL;", no_params())? > 0
        || count_of(port, "SELECT count() FROM sb_note GROUP ALL;", no_params())? > 0)
}

/// Whether the copy holds any value line (a line that is not a checkpoint or void).
pub fn has_value_lines(journal: &Journal) -> bool {
    match journal.lines_after(0, SCAN_MAX_BYTES) {
        Ok(lines) => lines.iter().any(|l| l.kind.field().is_some() || l.kind == voxvulgi_kernel::EntryKind::Repair),
        Err(_) => true,
    }
}

/// The binding of an open journal: `(state, write a checkpoint with the store id now)`.
pub fn decide(journal: &Journal, store_id: &str, store_has_rows: impl FnOnce() -> bool) -> (&'static str, bool) {
    if journal.last().is_none() {
        return ("bound", true);
    }
    match journal.bound_store_id() {
        Some(bound) if bound == store_id => ("bound", false),
        Some(_) => ("foreign", false),
        None if store_has_rows() || !has_value_lines(journal) => ("adopted", true),
        None => ("foreign", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_dir;
    use crate::JournalConfig;
    use serde_json::json;

    fn journal(name: &str) -> Journal {
        let dir = test_dir(name);
        Journal::open(JournalConfig::new(dir.join("primary"), dir.join("mirror"))).unwrap()
    }

    fn note(rev: u64) -> voxvulgi_kernel::EntryDraft {
        let mut key = serde_json::Map::new();
        key.insert("item_id".into(), json!("a"));
        voxvulgi_kernel::EntryDraft {
            kind: voxvulgi_kernel::EntryKind::NoteText, key, field: "text".into(), rev, after: json!("t"),
            save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: None, actor: "operator".into(), actor_verified: true, at_ms: 1,
        }
    }

    #[test]
    fn wp0364_binding_adopt_or_foreign() {
        // A fresh copy binds and gets a checkpoint at once.
        let fresh = journal("bind_fresh");
        assert_eq!(decide(&fresh, "store-a", || false), ("bound", true));
        // A copy whose last checkpoint names this store: bound; another store: foreign.
        fresh.set_store_id("store-a");
        fresh.append(&[note(1)]).unwrap();
        fresh.checkpoint(Default::default(), 1).unwrap();
        assert_eq!(decide(&fresh, "store-a", || false), ("bound", false));
        assert_eq!(decide(&fresh, "store-b", || true), ("foreign", false));
        // A copy written before WP-0364 (no store id): adopted when the store has rows or the copy
        // holds no saves, else foreign.
        let old = journal("bind_old");
        old.append(&[note(1)]).unwrap();
        assert_eq!(decide(&old, "store-a", || true), ("adopted", true));
        assert_eq!(decide(&old, "store-a", || false), ("foreign", false));
        let checkpoints_only = journal("bind_checkpoints");
        checkpoints_only.checkpoint(Default::default(), 1).unwrap();
        assert_eq!(decide(&checkpoints_only, "store-a", || false), ("adopted", true));
        assert!(FOREIGN_REASON.starts_with("This safety copy belongs to another library."));
    }
}
