//! Store binding of the safety copy (lead decision store-binding, VV-0364-TD-007) and "Start new
//! safety copy…" (decision start-new, VV-0364-TD-008).
//!
//! `sb_meta:store` names this store once. Checkpoints carry the store id, so the last one names
//! the store the safety copy belongs to. A copy of another store is foreign: no repair, no void,
//! no append, no checkpoint, saves off with a sentence. Nothing here deletes or moves a file.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use voxvulgi_journal::Journal;
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, SbError, StorePort};

use crate::journal_service::{allowed_root, config_for, data_dir_status, display, plain, write_override, DataDirStatus};
use crate::port_ext::{no_params, read_at};
use crate::Host;
pub(crate) use voxvulgi_journal::binding::*;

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
