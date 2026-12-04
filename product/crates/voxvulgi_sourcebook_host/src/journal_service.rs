//! The safety copy as a service (decision journal-location): where it lives, opening it, its
//! status and verify, the folder setting with copy-and-verify move, the mirror thread and the
//! shutdown checkpoint. The old folder of a move is left as it is (nothing is deleted).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_journal::{fold, same_volume, Journal, JournalConfig, JournalError, STATUS_FILE};
use voxvulgi_kernel::{value_kind_for_field, CancelFlag, EntryKind, ErrorCode, SbError};

use crate::port_ext::{no_params, read_at};
use crate::Host;

pub(crate) const OVERRIDE_FILE: &str = "sourcebook_data_dir.txt";
pub(crate) const PRIMARY_FOLDER: &str = "safety_copy";
const VERIFY_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const SAME_VOLUME_NOTE: &str = "The safety copy and its mirror are on the same disk; choose a folder on another disk in Options so one disk failure cannot lose both.";

#[derive(Debug, Clone, Serialize)]
pub struct DataDirStatus {
    pub current_dir: String,
    pub default_dir: String,
    pub using_default: bool,
    pub exists: bool,
    pub mirror_dir: String,
    pub same_volume: bool,
    pub last_seq: u64,
    pub saves_enabled: bool,
    pub reason: Option<String>,
    /// WP-0364: "bound", "adopted", "foreign" or "unavailable", and this store's id.
    pub binding: String,
    pub store_id: Option<String>,
}

pub(crate) fn default_root(paths: &AppPaths) -> PathBuf {
    paths.base_dir.join("sourcebook_data")
}

pub(crate) fn mirror_dir(paths: &AppPaths) -> PathBuf {
    paths.base_dir.join("sourcebook").join("safety_copy_mirror")
}

fn override_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join(OVERRIDE_FILE)
}

fn override_root(paths: &AppPaths) -> Option<PathBuf> {
    let text = std::fs::read_to_string(override_path(paths)).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

/// The Sourcebook data root: the override when set, else `<app data>/sourcebook_data`.
pub(crate) fn data_root(paths: &AppPaths) -> PathBuf {
    override_root(paths).unwrap_or_else(|| default_root(paths))
}

/// The first line of a folder's lowest-numbered segment (`None` when it holds no segment line).
fn first_line(dir: &Path) -> Option<Vec<u8>> {
    let first = journal_files(dir).ok()?.into_iter().find(|n| n != STATUS_FILE)?;
    let mut reader = std::io::BufReader::new(std::fs::File::open(dir.join(first)).ok()?);
    let mut line = Vec::new();
    std::io::BufRead::read_until(&mut reader, b'\n', &mut line).ok()?;
    (!line.is_empty()).then_some(line)
}

/// The mirror folder of a primary (decision start-new): `safety_copy_mirror` when it is empty or
/// holds the same chain (its first line equals the primary's), else the first
/// `safety_copy_mirror_<n>` (n = 2, 3, ...) that is empty, absent or holds the same chain. A
/// mirror of another chain is left as it is.
pub(crate) fn mirror_for(paths: &AppPaths, primary: &Path) -> PathBuf {
    let first = first_line(primary);
    let base = mirror_dir(paths);
    for n in 1..=1000u32 {
        let dir = if n == 1 { base.clone() } else { base.with_file_name(format!("safety_copy_mirror_{n}")) };
        match first_line(&dir) {
            None => return dir,
            Some(line) if first.as_ref() == Some(&line) => return dir,
            Some(_) => {}
        }
    }
    base
}

pub(crate) fn config_for(paths: &AppPaths, root: &Path) -> JournalConfig {
    let primary = root.join(PRIMARY_FOLDER);
    let mirror = mirror_for(paths, &primary);
    JournalConfig::new(primary, mirror)
}

pub(crate) fn open_journal(paths: &AppPaths) -> Result<Journal, JournalError> {
    Journal::open(config_for(paths, &data_root(paths)))
}

pub(crate) fn display(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text.into_owned(),
    }
}

pub(crate) fn data_dir_status(host: &Host) -> DataDirStatus {
    let root = data_root(&host.paths);
    let mirror = host.journal().map(|j| j.config().mirror_dir.clone()).unwrap_or_else(|| mirror_dir(&host.paths));
    let (saves_enabled, mut reason) = host.saves.get();
    let binding = crate::binding::binding(host);
    let same = same_volume(&root, &mirror);
    if saves_enabled && same {
        reason = Some(SAME_VOLUME_NOTE.into());
    }
    DataDirStatus {
        current_dir: display(&root),
        default_dir: display(&default_root(&host.paths)),
        using_default: override_root(&host.paths).is_none(),
        exists: root.join(PRIMARY_FOLDER).is_dir(),
        mirror_dir: display(&mirror),
        same_volume: same,
        last_seq: host.journal().and_then(|j| j.last()).map_or(0, |a| a.seq),
        saves_enabled,
        reason,
        binding: binding.state.to_owned(),
        store_id: binding.store_id,
    }
}

fn plain(message: impl Into<String>) -> SbError {
    SbError::invalid_input(message)
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Journal files of a folder (segments and the status file), by name.
fn journal_files(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    if dir.is_dir() {
        for entry in std::fs::read_dir(dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if (name.starts_with("sbj_") && name.ends_with(".jsonl")) || name == STATUS_FILE {
                names.push(name);
            }
        }
    }
    names.sort();
    Ok(names)
}

/// Copies every primary segment of `from` into `to` (creating it). A segment already in `to`
/// must be a byte prefix of the source; it is extended, never replaced. Each copy is checked by
/// SHA-256; the copy's chain is checked by opening it and reading every line.
pub(crate) fn copy_and_verify(from: &Path, to: &Path) -> Result<u64, String> {
    std::fs::create_dir_all(to).map_err(|e| format!("could not create {}: {e}", to.display()))?;
    let mut copied = 0;
    for name in journal_files(from).map_err(|e| e.to_string())? {
        if name == STATUS_FILE {
            continue;
        }
        let source = from.join(&name);
        let target = to.join(&name);
        let bytes = std::fs::read(&source).map_err(|e| format!("could not read {name}: {e}"))?;
        let existing = std::fs::read(&target).unwrap_or_default();
        if !bytes.starts_with(&existing) {
            return Err(format!("the folder already holds a different safety copy ({name}); choose an empty folder"));
        }
        if existing.len() < bytes.len() {
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&target)
                .map_err(|e| format!("could not write {name}: {e}"))?;
            file.write_all(&bytes[existing.len()..]).and_then(|()| file.sync_data())
                .map_err(|e| format!("could not write {name}: {e}"))?;
        }
        let (a, b) = (sha256_file(&source).map_err(|e| e.to_string())?, sha256_file(&target).map_err(|e| e.to_string())?);
        if a != b {
            return Err(format!("the copy of {name} differs from the original"));
        }
        copied += 1;
    }
    Ok(copied)
}

/// The canonical folder, refused outside the profile on an isolated proof profile.
pub(crate) fn allowed_root(isolated: bool, base: &Path, candidate: &Path) -> Result<PathBuf, SbError> {
    let canonical = candidate.canonicalize().map_err(|e| plain(e.to_string()))?;
    if isolated {
        let base = base.canonicalize().map_err(|e| plain(e.to_string()))?;
        if !canonical.starts_with(&base) {
            return Err(SbError::new(ErrorCode::NotPermitted, "An isolated proof profile keeps its safety copy inside the profile; choose a folder there."));
        }
    }
    Ok(canonical)
}

/// Moves the safety copy to `path` (or back to the default folder with `None`): copy every
/// segment, verify SHA-256 and the chain, then switch under the save gate. The old folder stays.
pub(crate) fn data_dir_set(host: &Host, path: Option<&str>, create_if_missing: bool) -> Result<DataDirStatus, SbError> {
    let paths = &host.paths;
    let new_root = match path {
        Some(path) => {
            let root = PathBuf::from(path.trim());
            if root.as_os_str().is_empty() {
                return Err(plain("Choose a folder for the safety copy."));
            }
            if !root.is_absolute() {
                return Err(plain(format!("Choose a full folder path, not {}.", root.display())));
            }
            root
        }
        None => default_root(paths),
    };
    if create_if_missing {
        std::fs::create_dir_all(&new_root).map_err(|e| plain(format!("The folder could not be created ({e}).")))?;
    }
    if !new_root.is_dir() {
        return Err(plain(format!("The folder {} does not exist.", display(&new_root))));
    }
    let canonical = allowed_root(host.profile.isolated(), &paths.base_dir, &new_root)?;
    let old_primary = data_root(paths).join(PRIMARY_FOLDER);
    let new_primary = canonical.join(PRIMARY_FOLDER);
    let same_folder = old_primary.canonicalize().ok().is_some_and(|old| old == new_primary);
    if !same_folder {
        // Under the gate: no save appends while the segments are copied and the journal switches.
        let _guard = host.gate.enter(&CancelFlag::new(), Duration::from_secs(30))?;
        copy_and_verify(&old_primary, &new_primary).map_err(|reason| SbError::new(ErrorCode::JournalFailed, format!("The safety copy was not moved: {reason}.")))?;
        let journal = Journal::open(config_for(paths, &canonical))
            .map_err(|e| SbError::new(ErrorCode::JournalFailed, format!("The moved safety copy did not check out ({e}); it was not switched.")))?;
        journal.raw_lines_after(0, VERIFY_MAX_BYTES)
            .map_err(|e| SbError::new(ErrorCode::JournalFailed, format!("The moved safety copy's chain did not check out ({e}); it was not switched.")))?;
        if let Some(old) = host.journal() {
            if journal.last() != old.last() {
                return Err(SbError::new(ErrorCode::JournalFailed, "The moved safety copy does not end where the old one ends; it was not switched."));
            }
        }
        write_override(paths, path.map(|_| display(&canonical)))?;
        if let Ok(mut slot) = host.journal.write() {
            *slot = Some(Arc::new(journal));
        }
        let (enabled, reason) = host.saves.get();
        if !enabled && reason.as_deref().is_some_and(|r| r.contains("not available")) {
            host.saves.set(true, None);
        }
    } else {
        write_override(paths, path.map(|_| display(&canonical)))?;
    }
    host.emit("sourcebook_data_dir", json!({"using_default": path.is_none()}), "info");
    Ok(data_dir_status(host))
}

/// Writes the override file atomically; `None` writes it empty (the default folder).
pub(crate) fn write_override(paths: &AppPaths, root: Option<String>) -> Result<(), SbError> {
    let target = override_path(paths);
    std::fs::create_dir_all(paths.config_dir()).map_err(|e| plain(e.to_string()))?;
    let part = target.with_extension("txt.part");
    std::fs::write(&part, root.map(|r| format!("{r}\n")).unwrap_or_default())
        .and_then(|()| std::fs::rename(&part, &target))
        .map_err(|e| plain(format!("The folder setting could not be saved ({e}).")))
}

#[derive(Deserialize)]
struct ItemRowFull {
    item_id: String,
    hash: Option<String>,
    #[serde(default)]
    hidden_everywhere: bool,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct NoteRowFull {
    #[serde(default)]
    target_kind: Option<String>,
    target_id: String,
    text: String,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

/// `(kind, item, field) -> (value, save_id)` of every Sourcebook row field a save wrote.
pub(crate) fn row_fields(host: &Host) -> Result<BTreeMap<(EntryKind, String, String), (Value, String)>, SbError> {
    let port = host.port();
    let items: Vec<ItemRowFull> = read_at(port, "SELECT item_id, hash, hidden_everywhere, removed, field_save FROM sb_item;", no_params(), 0)?;
    let notes: Vec<NoteRowFull> = read_at(port, "SELECT target_kind, target_id, text, field_save FROM sb_note;", no_params(), 0)?;
    let mut out = BTreeMap::new();
    for row in items {
        for (field, save) in &row.field_save {
            let value = match field.as_str() {
                "hidden_everywhere" => json!(row.hidden_everywhere),
                "hash" => json!(row.hash),
                "removed" => json!(row.removed),
                _ => continue,
            };
            if let Some(kind) = value_kind_for_field(field) {
                out.insert((kind, row.item_id.clone(), field.clone()), (value, save.clone()));
            }
        }
    }
    for row in notes {
        if let Some(save) = row.field_save.get("text") {
            // A subject note folds under "subject:<subject_id>" (VV-0361-TD-021).
            let subject = if row.target_kind.as_deref() == Some("subject") { format!("subject:{}", row.target_id) } else { row.target_id.clone() };
            out.insert((EntryKind::NoteText, subject, "text".into()), (json!(row.text), save.clone()));
        }
    }
    Ok(out)
}

pub(crate) fn verify(host: &Host) -> Result<Value, SbError> {
    let journal = host.journal().ok_or_else(|| SbError::new(ErrorCode::JournalUnavailable, "The safety copy is not open; check the folder in Options."))?;
    let (chain_ok, lines) = match journal.raw_lines_after(0, VERIFY_MAX_BYTES) {
        Ok(raw) => (true, raw.into_iter().map(|(_, line)| line).collect::<Vec<_>>()),
        Err(JournalError::ChainBroken { .. } | JournalError::Corrupt { .. }) => (false, Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let folded = fold(&lines);
    let mut rows = row_fields(host)?;
    // WP-0360 (VV-0360-TD-013) and WP-0361 (VV-0361-TD-025): the rows of the tag and subject kinds
    // and of subject notes, read for the subjects the journal names.
    let tag_keys: Vec<(EntryKind, String, String)> = folded.keys().filter(|key| voxvulgi_sourcebook::verify::covers(key)).cloned().collect();
    for (key, value) in voxvulgi_sourcebook::verify::row_values(host.port(), &tag_keys)? {
        rows.insert(key, (value, String::new()));
    }
    let mut mismatches = Vec::new();
    let mut push = |kind: EntryKind, item: &str, field: &str, journal_after: Value, row_value: Value| {
        if mismatches.len() < 20 {
            mismatches.push(json!({"kind": kind.as_str(), "item_id": item, "subject": item, "field": field, "journal_after": journal_after, "row_value": row_value}));
        }
    };
    let mut equal = chain_ok;
    for ((kind, item, field), (value, _)) in &rows {
        match folded.get(&(*kind, item.clone(), field.clone())) {
            Some(line) if line.after == *value => {}
            other => {
                equal = false;
                push(*kind, item, field, other.map_or(Value::Null, |l| l.after.clone()), value.clone());
            }
        }
    }
    for ((kind, item, field), line) in &folded {
        if !rows.contains_key(&(*kind, item.clone(), field.clone())) {
            equal = false;
            push(*kind, item, field, line.after.clone(), Value::Null);
        }
    }
    Ok(json!({
        "lines": lines.len(), "chain_ok": chain_ok, "folded_fields": folded.len(),
        "rows_checked": rows.len(), "equal": equal, "mismatches": mismatches,
        "unknown_kind_lines": lines.iter().filter(|l| l.kind.is_unknown()).count(),
    }))
}

pub(crate) fn status(host: &Host) -> Value {
    let mut value = host.journal().map(|j| serde_json::to_value(j.status()).unwrap_or(Value::Null)).unwrap_or_else(|| json!({}));
    let (saves_enabled, reason) = host.saves.get();
    if let Value::Object(map) = &mut value {
        map.insert("saves_enabled".into(), json!(saves_enabled));
        map.insert("reason".into(), json!(reason));
        map.insert("data_dir".into(), serde_json::to_value(data_dir_status(host)).unwrap_or(Value::Null));
        map.insert("lock_order_violations".into(), json!(voxvulgi_kernel::lock_order::violations()));
        let binding = crate::binding::binding(host);
        map.insert("binding".into(), json!(binding.state));
        map.insert("store_id".into(), json!(binding.store_id));
        if let Some(journal) = host.journal() {
            map.insert("primary_dir".into(), json!(display(&journal.config().primary_dir)));
            map.insert("mirror_dir".into(), json!(display(&journal.config().mirror_dir)));
        }
        map.insert("upkeep".into(), crate::upkeep::status(host));
        map.insert("restore_running".into(), json!(host.runs.restore_running()));
    }
    value
}

/// The mirror thread: every 2 s it copies the lines the mirror lacks (bounded by 500 ms) and
/// writes a `sourcebook_mirror` row when the primary moved on.
pub(crate) fn start_mirror(host: &Arc<Host>) {
    let Ok(mut slot) = host.mirror_thread.lock() else { return };
    if slot.is_some() {
        return;
    }
    let weak = Arc::downgrade(host);
    let stop = Arc::clone(&host.mirror_stop);
    *slot = std::thread::Builder::new().name("vv-sourcebook-mirror".into()).spawn(move || {
        let mut reported = None;
        while !stop.load(Ordering::SeqCst) {
            for _ in 0..20 {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let Some(host) = weak.upgrade() else { return };
            catch_up(&host, Duration::from_millis(500), &mut reported);
        }
    }).ok();
}

fn catch_up(host: &Host, budget: Duration, reported: &mut Option<u64>) {
    // A foreign safety copy is not copied into this profile's mirror.
    let Some(journal) = host.journal().filter(|_| !crate::binding::is_foreign(host)) else { return };
    match journal.mirror_catch_up(budget) {
        Ok(status) if *reported != Some(status.primary_last_seq) || status.behind > 0 => {
            *reported = Some(status.primary_last_seq);
            host.emit("sourcebook_mirror", json!({
                "primary_last_seq": status.primary_last_seq, "mirror_last_seq": status.mirror_last_seq, "behind": status.behind,
            }), "info");
        }
        Ok(_) => {}
        Err(error) => host.emit("sourcebook_mirror", json!({"error": error.to_string()}), "warn"),
    }
}

/// VV-0364-TD-030: refuse new commands; cancel runs; wait for in-flight saves and runs; the
/// removal window; the checkpoint (with the store id; none for a foreign copy); the final mirror
/// catch-up; join the threads.
pub(crate) fn shutdown(host: &Host, wait: Duration) {
    host.closing.store(true, Ordering::SeqCst);
    host.runs.cancel_all();
    host.upkeep_cancel.cancel();
    let deadline = Instant::now() + wait;
    while host.in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    host.mirror_stop.store(true, Ordering::SeqCst);
    host.upkeep_stop.store(true, Ordering::SeqCst);
    let in_flight = host.in_flight.load(Ordering::SeqCst);
    let foreign = crate::binding::is_foreign(host);
    if let Some(journal) = host.journal().filter(|_| !foreign) {
        let removal = crate::upkeep::shutdown_window(host);
        let checkpoint = crate::binding::checkpoint_now(host, &journal, Duration::from_millis(500));
        let mut reported = None;
        catch_up(host, Duration::from_secs(1), &mut reported);
        host.emit("sourcebook_shutdown", json!({"in_flight": in_flight, "checkpoint": checkpoint.as_ref().ok(), "error": checkpoint.err(), "removal_window": removal}), "info");
    } else {
        host.emit("sourcebook_shutdown", json!({"in_flight": in_flight, "checkpoint": null, "foreign": foreign}), "info");
    }
    for slot in [&host.mirror_thread, &host.upkeep_thread] {
        if let Some(thread) = slot.lock().ok().and_then(|mut slot| slot.take()) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use voxvulgi_kernel::EntryDraft;

    pub(crate) fn test_dir(name: &str) -> PathBuf {
        crate::schema::tests::test_dir(name)
    }

    fn draft(item: &str, rev: u64) -> EntryDraft {
        let mut key = serde_json::Map::new();
        key.insert("item_id".into(), json!(item));
        EntryDraft {
            kind: EntryKind::NoteText, key, field: "text".into(), rev, after: json!(format!("note {rev}")),
            save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: None, actor: "operator".into(),
            actor_verified: true, at_ms: 1,
        }
    }

    #[test]
    fn wp0359_data_dir_move_copies_and_verifies() {
        let base = test_dir("move");
        let old = base.join("old").join(PRIMARY_FOLDER);
        let mirror = base.join("mirror");
        let mut config = JournalConfig::new(old.clone(), mirror.clone());
        config.segment_max_bytes = 4096;
        let journal = Journal::open(config).unwrap();
        for rev in 1..=40 {
            journal.append(&[draft("a", rev)]).unwrap();
        }
        let segments = journal_files(&old).unwrap().into_iter().filter(|n| n != STATUS_FILE).count();
        assert!(segments > 1, "the test needs several segments");
        let new = base.join("new").join(PRIMARY_FOLDER);
        assert_eq!(copy_and_verify(&old, &new).unwrap() as usize, segments);
        for name in journal_files(&old).unwrap().into_iter().filter(|n| n != STATUS_FILE) {
            assert_eq!(sha256_file(&old.join(&name)).unwrap(), sha256_file(&new.join(&name)).unwrap(), "{name}");
        }
        let moved = Journal::open(JournalConfig::new(new.clone(), mirror.clone())).unwrap();
        assert_eq!(moved.last(), journal.last());
        assert_eq!(moved.raw_lines_after(0, u64::MAX).unwrap().len() as u64, journal.last().unwrap().seq);
        assert!(old.is_dir() && journal_files(&old).unwrap().len() >= segments, "the old folder stays as it was");
        // A second copy after more lines extends the moved segments (prefix), never replaces them.
        journal.append(&[draft("a", 41)]).unwrap();
        copy_and_verify(&old, &new).unwrap();
        // A folder holding another safety copy is refused.
        let other = base.join("other").join(PRIMARY_FOLDER);
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("sbj_00000001.jsonl"), b"{\"different\":true}\n").unwrap();
        assert!(copy_and_verify(&old, &other).unwrap_err().contains("different safety copy"));
    }

    #[test]
    fn wp0359_data_dir_isolated_profile_refuses_outside() {
        let profile = test_dir("profile");
        let outside = test_dir("outside");
        let inside = profile.join("data");
        std::fs::create_dir_all(&inside).unwrap();
        assert!(allowed_root(true, &profile, &inside).unwrap().ends_with("data"));
        assert_eq!(allowed_root(true, &profile, &outside).unwrap_err().code, ErrorCode::NotPermitted);
        // The installed profile may choose any folder (the operator's data disk).
        assert!(allowed_root(false, &profile, &outside).is_ok());
        let paths = AppPaths::new(profile.clone());
        assert_eq!(data_root(&paths), profile.join("sourcebook_data"));
        assert_eq!(config_for(&paths, &data_root(&paths)).primary_dir, profile.join("sourcebook_data").join("safety_copy"));
        assert_eq!(mirror_dir(&paths), profile.join("sourcebook").join("safety_copy_mirror"));
        assert_eq!(mirror_for(&paths, &profile.join("sourcebook_data").join("safety_copy")), mirror_dir(&paths), "an empty mirror is used");
        write_override(&paths, Some(inside.display().to_string())).unwrap();
        assert_eq!(data_root(&paths), inside);
        write_override(&paths, None).unwrap();
        assert_eq!(data_root(&paths), profile.join("sourcebook_data"), "an empty override is the default folder");
    }

    #[test]
    fn wp0364_mirror_folder_choice() {
        let profile = test_dir("mirror_choice");
        let paths = AppPaths::new(profile.clone());
        let primary_a = profile.join("a").join(PRIMARY_FOLDER);
        let mirror = mirror_dir(&paths);
        let journal = Journal::open(JournalConfig::new(primary_a.clone(), mirror.clone())).unwrap();
        journal.append(&[draft("a", 1)]).unwrap();
        journal.mirror_catch_up(Duration::from_secs(1)).unwrap();
        // The mirror holds the same chain: kept.
        assert_eq!(mirror_for(&paths, &primary_a), mirror);
        // Another chain (a new primary): the first free safety_copy_mirror_<n>; the old mirror stays.
        let before = std::fs::read(mirror.join("sbj_00000001.jsonl")).unwrap();
        let primary_b = profile.join("b").join(PRIMARY_FOLDER);
        let second = mirror_for(&paths, &primary_b);
        assert_eq!(second, profile.join("sourcebook").join("safety_copy_mirror_2"));
        let journal_b = Journal::open(JournalConfig::new(primary_b.clone(), second.clone())).unwrap();
        journal_b.append(&[draft("b", 1)]).unwrap();
        journal_b.mirror_catch_up(Duration::from_secs(1)).unwrap();
        assert_eq!(mirror_for(&paths, &primary_b), second, "the next start finds the same mirror");
        let primary_c = profile.join("c").join(PRIMARY_FOLDER);
        let journal_c = Journal::open(JournalConfig::new(primary_c.clone(), profile.join("elsewhere"))).unwrap();
        journal_c.append(&[draft("c", 1)]).unwrap();
        assert_eq!(mirror_for(&paths, &primary_c), profile.join("sourcebook").join("safety_copy_mirror_3"));
        assert_eq!(std::fs::read(mirror.join("sbj_00000001.jsonl")).unwrap(), before, "the old mirror is left as it is");
    }

    #[test]
    fn wp0364_shutdown_order() {
        let source = include_str!("journal_service.rs").replace("
", "
");
        let body = &source[source.find("pub(crate) fn shutdown(host: &Host, wait: Duration) {").unwrap()..];
        let body = &body[..body.find("
}
").unwrap()];
        let at = |marker: &str| body.find(marker).unwrap_or_else(|| panic!("{marker} missing"));
        let order = [
            at("host.closing.store(true"), at("host.runs.cancel_all()"), at("host.in_flight.load"),
            at("crate::upkeep::shutdown_window(host)"), at("crate::binding::checkpoint_now(host, &journal"),
            at("catch_up(host, Duration::from_secs(1)"), at("thread.join()"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "refuse, cancel runs, wait, removal window, checkpoint, catch-up, join: {order:?}");
        assert!(body.contains(".filter(|_| !foreign)"), "a foreign copy gets no checkpoint");
    }
}
