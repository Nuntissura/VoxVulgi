//! Status shapes, the `sbj_status.json` hint file and the one-volume check.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The only other file name written in a journal folder.
pub const STATUS_FILE: &str = "sbj_status.json";
const STATUS_TEMP: &str = "sbj_status.tmp";

#[derive(Debug, Clone, Serialize)]
pub struct MirrorStatus {
    pub primary_last_seq: u64,
    pub mirror_last_seq: u64,
    pub behind: u64,
    pub equal_tail_sha: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct JournalStatus {
    pub primary_dir: String,
    pub mirror_dir: String,
    pub same_volume: bool,
    pub last_seq: u64,
    pub last_checkpoint_seq: u64,
    pub mirror_last_seq: u64,
    pub segments: u64,
    pub bytes: u64,
}

/// `sbj_status.json`: a hint for tools; the segments are the truth.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct StatusFile {
    pub last_seq: u64,
    pub last_sha: String,
    pub last_checkpoint_seq: u64,
}

/// Rewrite the status file atomically (temp file, sync, rename over the old one).
pub(crate) fn write_status_file(dir: &Path, status: &StatusFile) -> std::io::Result<()> {
    let temp = dir.join(STATUS_TEMP);
    let bytes = serde_json::to_vec(status).map_err(std::io::Error::other)?;
    {
        let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_data()?;
    }
    fs::rename(&temp, dir.join(STATUS_FILE))
}

#[allow(dead_code)]
pub(crate) fn read_status_file(dir: &Path) -> Option<StatusFile> {
    serde_json::from_slice(&fs::read(dir.join(STATUS_FILE)).ok()?).ok()
}

/// The deepest existing ancestor (so a folder not made yet still names its volume).
fn existing(path: &Path) -> Option<PathBuf> {
    let mut current = Some(path);
    while let Some(p) = current {
        if let Ok(real) = fs::canonicalize(p) {
            return Some(real);
        }
        current = p.parent();
    }
    None
}

/// True when both folders live on one volume (one disk failure would lose both copies).
pub fn same_volume(a: &Path, b: &Path) -> bool {
    let (Some(a), Some(b)) = (existing(a), existing(b)) else { return false };
    #[cfg(windows)]
    {
        use std::path::Component;
        let prefix = |p: &Path| match p.components().next() {
            Some(Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy().to_ascii_lowercase(),
            _ => String::new(),
        };
        prefix(&a) == prefix(&b)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(&a), fs::metadata(&b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev(),
            _ => false,
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (a, b);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_dir;

    #[test]
    fn wp0359_status_file_round_trip_and_same_volume() {
        let dir = test_dir("status");
        let status = StatusFile { last_seq: 3, last_sha: "ab".repeat(32), last_checkpoint_seq: 0 };
        write_status_file(&dir, &status).unwrap();
        write_status_file(&dir, &StatusFile { last_seq: 4, ..status.clone() }).unwrap();
        assert_eq!(read_status_file(&dir).unwrap().last_seq, 4);
        let names: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec![STATUS_FILE.to_string()], "the temp file is renamed away");
        assert!(same_volume(&dir.join("a"), &dir.join("b/c")));
    }
}
