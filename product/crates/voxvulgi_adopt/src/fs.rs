//! The only door to an old job's files (VV-0365-TD-005): one-level listings and reads of the fixed
//! path table, no write method. Names holding `cookie`, `credential`, `token` or `auth` are never
//! opened, even inside the listed folders.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path};
use std::time::UNIX_EPOCH;

/// One file of a listed folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub modified_ms: i64,
}

/// Reading an old job: no recursion, no write.
pub trait JobFs: Send + Sync {
    /// The files directly in `dir` (sorted by name) and the number of its subfolders (never
    /// opened). An error when `dir` is not a readable folder.
    fn list_files(&self, dir: &Path) -> io::Result<(Vec<FileEntry>, usize)>;
    /// Opens one file for reading.
    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>>;
    /// The names of the folders directly in `dir` (sorted), used only to find the one `task_*`
    /// child of a chosen parent folder. Default: none.
    fn list_dirs(&self, _dir: &Path) -> io::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// The file system, read-only.
pub struct RealFs;

/// Words that mark a file never to open (lowercased compare).
pub const FORBIDDEN_WORDS: [&str; 4] = ["cookie", "credential", "token", "auth"];

/// True when the file name holds one of [`FORBIDDEN_WORDS`] (any case).
pub fn forbidden_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    FORBIDDEN_WORDS.iter().any(|w| lower.contains(w))
}

fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl JobFs for RealFs {
    fn list_files(&self, dir: &Path) -> io::Result<(Vec<FileEntry>, usize)> {
        let mut files = Vec::new();
        let mut folders = 0usize;
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders += 1;
            } else if kind.is_file() {
                let meta = entry.metadata()?;
                files.push(FileEntry { name: entry.file_name().to_string_lossy().into_owned(), size: meta.len(), modified_ms: modified_ms(&meta) });
            }
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok((files, folders))
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if forbidden_name(&name) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "this file is never opened"));
        }
        Ok(Box::new(File::open(path)?))
    }

    fn list_dirs(&self, dir: &Path) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                out.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
        out.sort();
        Ok(out)
    }
}

/// The relative path of the table a file may have (VV-0365-TD-006): the two lists in `logs/`, the
/// roster in `assistant_workspace/notes/`, and the direct files of the three folders.
pub fn allowed_open(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false };
    let parts: Vec<String> = match rel.components().map(|c| match c {
        Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
        _ => None,
    }).collect::<Option<Vec<_>>>() {
        Some(parts) => parts,
        None => return false,
    };
    let Some(name) = parts.last() else { return false };
    if forbidden_name(name) || name.is_empty() {
        return false;
    }
    let dir: Vec<&str> = parts[..parts.len() - 1].iter().map(String::as_str).collect();
    match dir.as_slice() {
        ["logs"] => name.ends_with(".media_items.jsonl") || name.ends_with(".supplemental_sub1080_unique_images.jsonl"),
        ["assistant_workspace", "notes"] => name.ends_with("_fansite_registry.json"),
        ["intake", "accepted"] | ["intake", "accepted", "operator_rejects"] | ["intake", "supplemental_sub1080_unique_images"] => true,
        _ => false,
    }
}

/// A [`JobFs`] that opens only what [`allowed_open`] allows under the task folder (listings pass).
pub(crate) struct Guarded<'a> {
    pub inner: &'a dyn JobFs,
    pub root: &'a Path,
}

impl JobFs for Guarded<'_> {
    fn list_files(&self, dir: &Path) -> io::Result<(Vec<FileEntry>, usize)> {
        self.inner.list_files(dir)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn Read>> {
        if !allowed_open(self.root, path) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "outside the old job's file table"));
        }
        self.inner.open(path)
    }

    fn list_dirs(&self, dir: &Path) -> io::Result<Vec<String>> {
        self.inner.list_dirs(dir)
    }
}
