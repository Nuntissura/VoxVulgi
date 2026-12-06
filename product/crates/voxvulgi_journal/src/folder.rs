//! Safety-copy folder helpers (WP-0362 MT-01 S2, decisions split-first and mt01-split), moved as
//! they were from the host's `journal_service.rs`: the folder constants, the data folder status,
//! a folder's first line and journal files, the copy-and-verify of a move, the allowed root, path
//! display and the plain input error. Nothing here names the host, `AppPaths` or the engine; the
//! host re-exports this module, so its callers are unchanged. Nothing here deletes a file.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};
use voxvulgi_kernel::{ErrorCode, SbError};

use crate::STATUS_FILE;

pub const OVERRIDE_FILE: &str = "sourcebook_data_dir.txt";
pub const PRIMARY_FOLDER: &str = "safety_copy";
pub const VERIFY_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const SAME_VOLUME_NOTE: &str = "The safety copy and its mirror are on the same disk; choose a folder on another disk in Options so one disk failure cannot lose both.";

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

/// The first line of a folder's lowest-numbered segment (`None` when it holds no segment line).
pub fn first_line(dir: &Path) -> Option<Vec<u8>> {
    let first = journal_files(dir).ok()?.into_iter().find(|n| n != STATUS_FILE)?;
    let mut reader = std::io::BufReader::new(std::fs::File::open(dir.join(first)).ok()?);
    let mut line = Vec::new();
    std::io::BufRead::read_until(&mut reader, b'\n', &mut line).ok()?;
    (!line.is_empty()).then_some(line)
}

pub fn display(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text.into_owned(),
    }
}

pub fn plain(message: impl Into<String>) -> SbError {
    SbError::invalid_input(message)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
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
pub fn journal_files(dir: &Path) -> std::io::Result<Vec<String>> {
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
pub fn copy_and_verify(from: &Path, to: &Path) -> Result<u64, String> {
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
pub fn allowed_root(isolated: bool, base: &Path, candidate: &Path) -> Result<PathBuf, SbError> {
    let canonical = candidate.canonicalize().map_err(|e| plain(e.to_string()))?;
    if isolated {
        let base = base.canonicalize().map_err(|e| plain(e.to_string()))?;
        if !canonical.starts_with(&base) {
            return Err(SbError::new(ErrorCode::NotPermitted, "An isolated proof profile keeps its safety copy inside the profile; choose a folder there."));
        }
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_dir;
    use crate::{Journal, JournalConfig};
    use serde_json::json;
    use voxvulgi_kernel::{EntryDraft, EntryKind};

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
}
