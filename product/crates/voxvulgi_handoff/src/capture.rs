//! WP-0367 (decisions capture-sequence, hard-link, staging, picture-types; VV-0367-TD-014 onward):
//! the file steps of one fetched Sourcebook picture.
//!
//! - A part `<data root>/.staging/cap-<scrape id>.part` is written only from bytes whose SHA-256 is
//!   the scrape id (create_new, write, sync_all); an existing part holding other bytes is a proven
//!   torn write and is replaced.
//! - The final name `<data root>/<first 3 hex>/<scrape id>.<type>` is made only by
//!   `std::fs::hard_link` from the part: never `rename`, which replaces an existing file on Windows.
//!   An existing final name is compared by a streamed SHA-256 against the scrape id (its name).
//! - Create, link and remove retry only on raw OS errors 5, 32 and 33 (1, 2, 4 to 256 ms, at most
//!   2,000 ms in total). The only file this module removes is `part_path(data_root, scrape_id)`.
//!
//! Every file call goes through [`Files`] ([`StdFiles`] in production) so tests count them.

use crate::hash::{is_scrape_id, BUFFER_BYTES};
use crate::sniff::{sniff_type, SNIFF_BYTES};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The staging folder inside the data root (shared with WP-0362's `attach-<upload id>.part`).
pub const STAGING_DIR: &str = ".staging";
/// Raw OS errors a create, link or remove is retried on: access denied, sharing and lock violation.
pub const RETRY_CODES: [i32; 3] = [5, 32, 33];
/// The longest single wait and the total wait of [`with_retry`].
pub const RETRY_MAX_DELAY_MS: u64 = 256;
pub const RETRY_TOTAL_MS: u64 = 2_000;

/// The file calls of this module.
pub trait Files: Send + Sync {
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    /// A new file for writing; fails with `AlreadyExists` when the name exists.
    fn create_new(&self, path: &Path) -> io::Result<File>;
    fn open(&self, path: &Path) -> io::Result<File>;
    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// The real file system.
pub struct StdFiles;

impl Files for StdFiles {
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }
    fn create_new(&self, path: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).create_new(true).open(path)
    }
    fn open(&self, path: &Path) -> io::Result<File> {
        File::open(path)
    }
    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::hard_link(from, to)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartWrite {
    Written,
    /// The part already held these bytes.
    AlreadyEqual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Linked,
    /// The final name already holds these bytes (a second find of the file).
    AlreadyEqual,
    /// The final name holds other bytes; nothing was overwritten.
    Conflict,
    NoPart,
    /// The link failed after the retries with this raw OS error (0: none); a code of
    /// `LINK_UNSUPPORTED_CODES` means this disk cannot hard-link.
    NotLinkable(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalState {
    Absent,
    Equal,
    Different,
}

/// `<data root>/.staging/cap-<scrape id>.part`.
pub fn part_path(data_root: &Path, scrape_id: &str) -> PathBuf {
    data_root.join(STAGING_DIR).join(format!("cap-{scrape_id}.part"))
}

/// Initial unfiled path. For a live store use [`crate::filing::resolve`].
pub fn store_path(data_root: &Path, scrape_id: &str, file_type: &str) -> PathBuf {
    data_root.join(scrape_id.get(..3).unwrap_or(scrape_id)).join(format!("{scrape_id}.{file_type}"))
}

/// The scrape id of a `cap-<64 lowercase hex>.part` name; None for every other name.
pub fn is_part_name(name: &str) -> Option<String> {
    name.strip_prefix("cap-").and_then(|r| r.strip_suffix(".part")).filter(|id| is_scrape_id(id)).map(str::to_owned)
}

/// A picture's type from its bytes only: jpg, png, gif, webp, bmp or tif by `sniff_type`'s magic
/// numbers; avif or heic from the ISO-BMFF `ftyp` box's major and compatible brands (avif or avis
/// gives avif, else heic, heix, heim or heis gives heic); None otherwise (SVG and unknown bytes).
pub fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    let sniffed = sniff_type(&bytes[..bytes.len().min(SNIFF_BYTES)], None);
    if let Some(kind) = ["jpg", "png", "gif", "webp", "bmp", "tif"].into_iter().find(|k| *k == sniffed) {
        return Some(kind);
    }
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    let size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = if size == 0 { bytes.len() } else { size.min(bytes.len()) };
    if end < 16 {
        return None;
    }
    let brands: Vec<&[u8]> = std::iter::once(&bytes[8..12]).chain(bytes[16..end].chunks_exact(4)).collect();
    if brands.iter().any(|b| matches!(*b, b"avif" | b"avis")) {
        Some("avif")
    } else if brands.iter().any(|b| matches!(*b, b"heic" | b"heix" | b"heim" | b"heis")) {
        Some("heic")
    } else {
        None
    }
}

/// `op` retried on raw OS errors 5, 32 and 33 only, after 1, 2, 4 ... 256 ms waits, at most
/// 2,000 ms of waiting in total; then its last error.
pub fn with_retry<T>(op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    with_retry_using(&|d| std::thread::sleep(d), op)
}

/// [`with_retry`] with the waits given to `sleep` (tests).
pub fn with_retry_using<T>(sleep: &dyn Fn(Duration), mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let (mut delay, mut waited) = (1u64, 0u64);
    loop {
        match op() {
            Err(e) if e.raw_os_error().is_some_and(|c| RETRY_CODES.contains(&c)) && waited < RETRY_TOTAL_MS => {
                let wait = delay.min(RETRY_TOTAL_MS - waited);
                sleep(Duration::from_millis(wait));
                waited += wait;
                delay = (delay * 2).min(RETRY_MAX_DELAY_MS);
            }
            other => return other,
        }
    }
}

fn retry<T>(files: &dyn Files, op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    with_retry_using(&|d| files.sleep(d), op)
}

/// The lowercase hex SHA-256 of a file, streamed in 1 MiB reads.
fn file_sha256(files: &dyn Files, path: &Path) -> io::Result<String> {
    let mut file = files.open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; BUFFER_BYTES];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(hex::encode(hasher.finalize())),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Write the part of `bytes`: InvalidInput before any file call when their SHA-256 is not
/// `scrape_id`; `AlreadyEqual` when the part already holds them; a part holding other bytes (a torn
/// write) is removed and written again. `half_written` runs after the first half is written and
/// before the rest and `sync_all` (the crash harness's PartHalfWritten).
pub fn write_part(data_root: &Path, scrape_id: &str, bytes: &[u8], half_written: &dyn Fn()) -> io::Result<PartWrite> {
    write_part_with(&StdFiles, data_root, scrape_id, bytes, half_written)
}

pub fn write_part_with(files: &dyn Files, data_root: &Path, scrape_id: &str, bytes: &[u8], half_written: &dyn Fn()) -> io::Result<PartWrite> {
    if !is_scrape_id(scrape_id) || hex::encode(Sha256::digest(bytes)) != scrape_id {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the bytes do not hash to the scrape id"));
    }
    retry(files, || files.create_dir_all(&data_root.join(STAGING_DIR)))?;
    let part = part_path(data_root, scrape_id);
    let mut replaced = false;
    loop {
        match retry(files, || files.create_new(&part)) {
            Ok(mut file) => {
                let half = bytes.len() / 2;
                file.write_all(&bytes[..half])?;
                half_written();
                file.write_all(&bytes[half..])?;
                file.sync_all()?;
                return Ok(PartWrite::Written);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && !replaced => {
                if part_matches_with(files, data_root, scrape_id)? {
                    return Ok(PartWrite::AlreadyEqual);
                }
                remove_part_with(files, data_root, scrape_id)?;
                replaced = true;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Place the part at its final name by hard link (never rename, never a copy).
pub fn place_part(data_root: &Path, scrape_id: &str, file_type: &str) -> Place {
    place_part_with(&StdFiles, data_root, scrape_id, file_type)
}

pub fn place_part_with(files: &dyn Files, data_root: &Path, scrape_id: &str, file_type: &str) -> Place {
    let part = part_path(data_root, scrape_id);
    if fs::symlink_metadata(&part).is_err() {
        return Place::NoPart;
    }
    let Ok((_guard, target)) = crate::filing::locked_path(data_root, scrape_id, file_type) else {
        return Place::Conflict;
    };
    let code = |e: &io::Error| e.raw_os_error().unwrap_or(0);
    if let Some(folder) = target.parent() {
        if let Err(e) = retry(files, || files.create_dir_all(folder)) {
            return Place::NotLinkable(code(&e));
        }
    }
    match retry(files, || files.hard_link(&part, &target)) {
        Ok(()) => Place::Linked,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match state_at(files, &target, scrape_id) {
            Ok(FinalState::Equal) => Place::AlreadyEqual,
            Ok(FinalState::Different) => Place::Conflict,
            Ok(FinalState::Absent) => Place::NotLinkable(code(&e)),
            Err(read) => Place::NotLinkable(code(&read)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Place::NoPart,
        // A code of the public crate::LINK_UNSUPPORTED_CODES (the disk cannot hard-link) or any other
        // failure after the retries: the caller tells them apart by the code.
        Err(e) => Place::NotLinkable(code(&e)),
    }
}

/// Remove `part_path(data_root, scrape_id)` (the only path this module removes); Ok(false) when absent.
pub fn remove_part(data_root: &Path, scrape_id: &str) -> io::Result<bool> {
    remove_part_with(&StdFiles, data_root, scrape_id)
}

pub fn remove_part_with(files: &dyn Files, data_root: &Path, scrape_id: &str) -> io::Result<bool> {
    let part = part_path(data_root, scrape_id);
    match retry(files, || files.remove_file(&part)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The scrape ids of the `cap-*.part` names in `.staging`, sorted; a missing `.staging` is empty.
pub fn list_parts(data_root: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(data_root.join(STAGING_DIR)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut ids: Vec<String> = entries.flatten().filter_map(|e| is_part_name(&e.file_name().to_string_lossy())).collect();
    ids.sort();
    Ok(ids)
}

/// Whether the part's bytes hash to its scrape id (streamed); an absent part is an error.
pub fn part_matches(data_root: &Path, scrape_id: &str) -> io::Result<bool> {
    part_matches_with(&StdFiles, data_root, scrape_id)
}

pub fn part_matches_with(files: &dyn Files, data_root: &Path, scrape_id: &str) -> io::Result<bool> {
    Ok(file_sha256(files, &part_path(data_root, scrape_id))? == scrape_id)
}

/// The final name: absent, or holding bytes that hash (streamed) to its scrape id or not.
pub fn final_state(data_root: &Path, scrape_id: &str, file_type: &str) -> io::Result<FinalState> {
    final_state_with(&StdFiles, data_root, scrape_id, file_type)
}

pub fn final_state_with(files: &dyn Files, data_root: &Path, scrape_id: &str, file_type: &str) -> io::Result<FinalState> {
    let (_guard, path) = crate::filing::locked_path(data_root, scrape_id, file_type)?;
    state_at(files, &path, scrape_id)
}

fn state_at(files: &dyn Files, path: &Path, scrape_id: &str) -> io::Result<FinalState> {
    match file_sha256(files, path) {
        Ok(hash) if hash == scrape_id => Ok(FinalState::Equal),
        Ok(_) => Ok(FinalState::Different),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(FinalState::Absent),
        Err(e) => Err(e),
    }
}
