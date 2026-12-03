//! Store binding of the safety copy (lead decision store-binding, VV-0364-TD-007) and "Start new
//! safety copy…" (decision start-new, VV-0364-TD-008).
//!
//! `sb_meta:store` names this store once. Checkpoints carry the store id, so the last one names
//! the store the safety copy belongs to. A copy of another store is foreign: no repair, no void,
//! no append, no checkpoint, saves off with a sentence. Nothing here deletes or moves a file.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;
use voxvulgi_journal::Journal;
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, SbError, StorePort};

use crate::journal_service::{allowed_root, config_for, data_dir_status, display, write_override, DataDirStatus};
use crate::port_ext::{count_of, no_params, read_at};
use crate::Host;

/// VV-0364-POLICY-031.
pub(crate) const FOREIGN_REASON: &str = "This safety copy belongs to another library. Start a new safety copy; then you can restore from the old folder.";
/// A tail this large is never read in full to look for value lines; such a copy has saves.
const SCAN_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Binding {
    /// "bound", "adopted", "foreign" or "unavailable".
    pub state: &'static str,
    pub store_id: Option<String>,
}

const STORE_READ_SQL: &str = "SELECT VALUE store_id FROM ONLY type::record('sb_meta', 'store');";
const STORE_WRITE_SQL: &str = "UPSERT type::record('sb_meta', 'store') MERGE {store_id: $id, created_at_ms: $at} RETURN NONE;";

/// `sb_meta:store.store_id`, created once (a second start keeps the same id).
pub(crate) fn ensure_store_id(port: &dyn StorePort) -> Result<String, SbError> {
    let found: Option<String> = read_at(port, STORE_READ_SQL, no_params(), 0)?;
    if let Some(id) = found.filter(|id| !id.is_empty()) {
        return Ok(id);
    }
    port.commit(STORE_WRITE_SQL, json!({"id": crate::new_uuid(), "at": now_ms()}))?;
    read_at::<Option<String>>(port, STORE_READ_SQL, no_params(), 0)?
        .ok_or_else(|| SbError::new(ErrorCode::StoreRefused, "The library store did not keep its Sourcebook store id; check Diagnostics."))
}

pub(crate) fn has_rows(port: &dyn StorePort) -> Result<bool, SbError> {
    Ok(count_of(port, "SELECT count() FROM sb_item GROUP ALL;", no_params())? > 0
        || count_of(port, "SELECT count() FROM sb_note GROUP ALL;", no_params())? > 0)
}

/// Whether the copy holds any value line (a line that is not a checkpoint or void).
fn has_value_lines(journal: &Journal) -> bool {
    match journal.lines_after(0, SCAN_MAX_BYTES) {
        Ok(lines) => lines.iter().any(|l| l.kind.field().is_some() || l.kind == voxvulgi_kernel::EntryKind::Repair),
        Err(_) => true,
    }
}

/// The binding of an open journal: `(state, write a checkpoint with the store id now)`.
pub(crate) fn decide(journal: &Journal, store_id: &str, store_has_rows: impl FnOnce() -> bool) -> (&'static str, bool) {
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

/// Appends a checkpoint now (it carries the store id set on the journal) under the save gate.
pub(crate) fn checkpoint_now(host: &Host, journal: &Journal, wait: Duration) -> Result<u64, String> {
    let counts = host.row_counts.lock().map(|c| c.clone()).unwrap_or_default();
    let _guard = host.gate.enter(&CancelFlag::new(), wait).map_err(|e| e.message)?;
    journal.checkpoint(counts, now_ms()).map(|a| a.seq).map_err(|e| e.to_string())
}

pub(crate) fn binding(host: &Host) -> Binding {
    host.binding.lock().map(|b| b.clone()).unwrap_or_default()
}

pub(crate) fn set_binding(host: &Host, state: &'static str, store_id: Option<String>) {
    if let Ok(mut slot) = host.binding.lock() {
        *slot = Binding { state, store_id };
    }
}

pub(crate) fn is_foreign(host: &Host) -> bool {
    binding(host).state == "foreign"
}

fn plain(message: impl Into<String>) -> SbError {
    SbError::invalid_input(message)
}

/// "Start new safety copy…" (window command `sourcebook_data_dir_start_new`).
pub(crate) fn start_new(host: &Host, path: &str, create_if_missing: bool) -> Result<DataDirStatus, SbError> {
    let current = binding(host);
    if current.state != "foreign" && current.state != "unavailable" {
        return Err(plain("A new safety copy is started only when the current one belongs to another library or is not available."));
    }
    let store_id = current.store_id.clone().map_or_else(|| ensure_store_id(host.port()), Ok)?;
    let root = PathBuf::from(path.trim());
    if root.as_os_str().is_empty() || !root.is_absolute() {
        return Err(plain("Choose a full folder path for the new safety copy."));
    }
    if create_if_missing {
        std::fs::create_dir_all(&root).map_err(|e| plain(format!("The folder could not be created ({e}).")))?;
    }
    if !root.is_dir() {
        return Err(plain(format!("The folder {} does not exist.", display(&root))));
    }
    if std::fs::read_dir(&root).map_err(|e| plain(e.to_string()))?.next().is_some() {
        return Err(plain("Choose an empty folder for the new safety copy; this one already holds files."));
    }
    let canonical = allowed_root(host.profile.isolated(), &host.paths.base_dir, &root)?;
    let journal = Journal::open(config_for(&host.paths, &canonical))
        .map_err(|e| SbError::new(ErrorCode::JournalFailed, format!("The new safety copy could not be started ({e}).")))?;
    journal.set_store_id(&store_id);
    if let Ok(counts) = crate::schema::row_counts(host.port()) {
        journal.set_row_counts(counts.clone());
        if let Ok(mut slot) = host.row_counts.lock() {
            *slot = counts;
        }
    }
    let seq = checkpoint_now(host, &journal, Duration::from_secs(30))
        .map_err(|e| SbError::new(ErrorCode::JournalFailed, format!("The new safety copy could not be started ({e}).")))?;
    write_override(&host.paths, Some(display(&canonical)))?;
    if let Ok(mut slot) = host.journal.write() {
        *slot = Some(Arc::new(journal));
    }
    set_binding(host, "bound", Some(store_id));
    host.saves.set(true, None);
    host.emit("sourcebook_binding", json!({"binding": "bound", "journal_last_seq": seq, "adopted": false, "started_new": true}), "info");
    Ok(data_dir_status(host))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::tests::test_dir;
    use voxvulgi_journal::JournalConfig;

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
