//! Attachment files (VV-0362-TD-040, TD-041, TD-056): parts staged as
//! `<data root>/.staging/attach-<upload id>.part` (created with create_new by part 0, later parts
//! appended in order), stored at `<data root>/attachments/<3 hex>/<scrape id>.<type>` by hard link
//! (create_new semantics through `voxvulgi_handoff::Placer`), read back in parts. The only files
//! removed are this module's own staging names.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use voxvulgi_handoff::{sha256_file, sniff_type, Placed, Placer};
use voxvulgi_kernel::{ErrorCode, SbError};

use crate::{MAX_PARTS, MAX_PICTURE_BYTES, MAX_UPLOAD_PART_BYTES, PART_BYTES, STAGING_TTL_MS};

/// Picture types an attachment may have.
pub const PICTURE_TYPES: [&str; 4] = ["png", "jpg", "webp", "gif"];

/// A stored picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StoredPicture {
    pub scrape_id: String,
    pub file_type: String,
    pub size: u64,
    /// The file already held these bytes.
    pub reused_file: bool,
}

/// `<data root>/attachments/<3 hex>/<scrape id>.<type>`.
pub fn attachment_path(data_root: &Path, scrape_id: &str, file_type: &str) -> PathBuf {
    data_root.join("attachments").join(scrape_id.get(..3).unwrap_or("000")).join(format!("{scrape_id}.{file_type}"))
}

fn is_upload_id(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 36 && b.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { matches!(c, b'0'..=b'9' | b'a'..=b'f') })
}

/// `<data root>/.staging/attach-<upload id>.part` of a lowercase UUID upload id.
pub fn staging_path(data_root: &Path, upload_id: &str) -> Result<PathBuf, SbError> {
    if !is_upload_id(upload_id) {
        return Err(SbError::invalid_input("Send upload_id as a lowercase UUID; start the picture again."));
    }
    Ok(data_root.join(".staging").join(format!("attach-{upload_id}.part")))
}

fn io_error(what: &str, e: std::io::Error) -> SbError {
    SbError::new(ErrorCode::StoreUnavailable, format!("{what} ({e}); check the Sourcebook data folder."))
}

/// Removes an upload's own staging name (a refused upload, D16); nothing else is touched.
pub fn discard_upload(data_root: &Path, upload_id: &str) {
    if let Ok(path) = staging_path(data_root, upload_id) {
        let _ = fs::remove_file(path);
    }
}

/// Runs `step` of an upload; a refusal removes the upload's own staging name at once (D16).
fn or_discard<T>(data_root: &Path, upload_id: &str, step: impl FnOnce() -> Result<T, SbError>) -> Result<T, SbError> {
    let result = step();
    if result.is_err() {
        discard_upload(data_root, upload_id);
    }
    result
}

/// [`put_part`] of a part sent as standard base64 (the bridge's form); a refusal, also of the text,
/// removes the upload's staging name.
pub fn put_part_base64(data_root: &Path, upload_id: &str, index: u32, total: u32, text: &str) -> Result<u64, SbError> {
    staging_path(data_root, upload_id)?;
    or_discard(data_root, upload_id, || put_part(data_root, upload_id, index, total, &decode_base64(text)?))
}

/// Appends part `index` of `total` (create_new on index 0, parts in order). Every part but the last
/// holds the upload's part size, which part 0 sets: [`PART_BYTES`] to [`MAX_UPLOAD_PART_BYTES`]
/// (the largest part whose base64 fits the bridge's 128 KiB body); the staged length must be
/// `index` whole parts and stays within 10 MiB. Answers the bytes staged. A refusal removes the
/// upload's staging name at once (D16). Parts are not flushed one by one: [`finish_upload`] flushes
/// the staged file once before it is hashed and stored.
pub fn put_part(data_root: &Path, upload_id: &str, index: u32, total: u32, bytes: &[u8]) -> Result<u64, SbError> {
    let path = staging_path(data_root, upload_id)?;
    or_discard(data_root, upload_id, || {
        if !(1..=MAX_PARTS).contains(&total) || index >= total {
            return Err(SbError::invalid_input(format!("A picture travels in 1 to {MAX_PARTS} parts; send index below total.")));
        }
        let last = index + 1 == total;
        let staged = if index == 0 { 0 } else {
            fs::metadata(&path).map(|m| m.len()).map_err(|_| SbError::invalid_input("A part is missing: part 0 was not received; start the picture again."))?
        };
        let part = if index == 0 { bytes.len() as u64 } else { staged / u64::from(index) };
        let sized = (PART_BYTES as u64..=MAX_UPLOAD_PART_BYTES as u64).contains(&part) || (index == 0 && last);
        if bytes.is_empty() || bytes.len() > MAX_UPLOAD_PART_BYTES || !sized || staged != u64::from(index) * part || (!last && bytes.len() as u64 != part) || bytes.len() as u64 > part {
            return Err(SbError::invalid_input("A part is missing, came twice or has another size than part 0 (65,536 to 96,000 bytes); start the picture again."));
        }
        if staged + bytes.len() as u64 > MAX_PICTURE_BYTES {
            return Err(SbError::new(ErrorCode::TooLarge, "A pasted picture is at most 10 MiB; attach a smaller picture."));
        }
        let mut file = if index == 0 {
            fs::create_dir_all(path.parent().unwrap_or(data_root)).map_err(|e| io_error("The staging folder could not be made", e))?;
            OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => SbError::invalid_input("This upload was already started; start the picture again with a new upload_id."),
                _ => io_error("The picture part could not be staged", e),
            })?
        } else {
            OpenOptions::new().append(true).open(&path).map_err(|e| io_error("The picture part could not be staged", e))?
        };
        file.write_all(bytes).map_err(|e| io_error("The picture part could not be staged", e))?;
        Ok(staged + bytes.len() as u64)
    })
}

/// Checks size (1 byte to 10 MiB) and hash, sniffs the type (png, jpg, webp, gif), stores the
/// staged bytes (an existing file of equal bytes is reused; other bytes under the name are a
/// conflict) and then removes its own staging name. A refusal removes the staging name too (D16)
/// and writes nothing else.
pub fn finish_upload(data_root: &Path, upload_id: &str, sha256: &str, size: u64) -> Result<StoredPicture, SbError> {
    staging_path(data_root, upload_id)?;
    or_discard(data_root, upload_id, || finish_staged(data_root, upload_id, sha256, size))
}

fn finish_staged(data_root: &Path, upload_id: &str, sha256: &str, size: u64) -> Result<StoredPicture, SbError> {
    let staged = staging_path(data_root, upload_id)?;
    let sha256 = sha256.trim().to_ascii_lowercase();
    if !crate::is_hex64(&sha256) {
        return Err(SbError::invalid_input("Send sha256 as 64 hex characters."));
    }
    if size == 0 || size > MAX_PICTURE_BYTES {
        return Err(SbError::new(ErrorCode::TooLarge, "A pasted picture is at most 10 MiB; attach a smaller picture."));
    }
    let on_disk = fs::metadata(&staged).map(|m| m.len()).map_err(|_| SbError::invalid_input("The picture's parts were not received; paste it again."))?;
    if on_disk != size {
        return Err(SbError::invalid_input("A part of the picture is missing; paste it again."));
    }
    // D16: one flush of the whole staged file (parts are not flushed one by one; 13 ms each) before
    // it is hashed and linked into place, so the stored picture is on disk before its row is saved.
    OpenOptions::new().append(true).open(&staged).and_then(|f| f.sync_all()).map_err(|e| io_error("The staged picture could not be flushed", e))?;
    let (hash, _) = sha256_file(&staged, &|| false).map_err(|e| io_error("The staged picture could not be read", e))?;
    if hash != sha256 {
        return Err(SbError::invalid_input("The picture arrived changed (its SHA-256 differs); paste it again."));
    }
    let mut head = [0u8; 16];
    let read = File::open(&staged).and_then(|mut f| f.read(&mut head)).map_err(|e| io_error("The staged picture could not be read", e))?;
    let file_type = sniff_type(&head[..read], None);
    if !PICTURE_TYPES.contains(&file_type.as_str()) {
        return Err(SbError::invalid_input("Only PNG, JPEG, WebP or GIF pictures can be attached."));
    }
    let folder = attachment_path(data_root, &sha256, &file_type).parent().map(Path::to_path_buf).unwrap_or_default();
    fs::create_dir_all(&folder).map_err(|e| io_error("The attachments folder could not be made", e))?;
    let reused_file = match Placer::new().place(&staged, &folder, Some(&sha256), true) {
        Placed::Placed { .. } => false,
        Placed::AlreadyThere { .. } => true,
        Placed::Conflict { .. } => return Err(SbError::new(ErrorCode::StoreConflict, "Another file holds this picture's name; check the Sourcebook data folder.")),
        Placed::RemovedSince { .. } | Placed::Unreadable { .. } => return Err(SbError::new(ErrorCode::StoreUnavailable, "The picture could not be stored; check the Sourcebook data folder.")),
    };
    let _ = fs::remove_file(&staged);
    Ok(StoredPicture { scrape_id: sha256, file_type, size, reused_file })
}

/// Removes this crate's own `attach-*.part` staging names last written more than an hour before
/// `now_ms`; answers how many.
pub fn sweep_staging(data_root: &Path, now_ms: i64) -> usize {
    let Ok(entries) = fs::read_dir(data_root.join(".staging")) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let own = name.strip_prefix("attach-").and_then(|r| r.strip_suffix(".part")).is_some_and(is_upload_id);
        let Ok(meta) = entry.metadata() else { continue };
        let written = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(i64::MAX, |d| d.as_millis() as i64);
        if own && meta.is_file() && now_ms.saturating_sub(written) > STAGING_TTL_MS && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// At most `length` (<= 65,536) bytes of a stored picture from `offset`.
pub fn read_part(data_root: &Path, scrape_id: &str, file_type: &str, offset: u64, length: usize) -> Result<Vec<u8>, SbError> {
    if !crate::is_hex64(scrape_id) || !PICTURE_TYPES.contains(&file_type) || length == 0 || length > PART_BYTES {
        return Err(SbError::invalid_input("Ask for 1 to 65,536 bytes of an attached picture."));
    }
    let mut file = File::open(attachment_path(data_root, scrape_id, file_type)).map_err(|_| SbError::new(ErrorCode::NotFound, "Picture file missing."))?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| io_error("The picture could not be read", e))?;
    let mut out = Vec::with_capacity(length);
    file.take(length as u64).read_to_end(&mut out).map_err(|e| io_error("The picture could not be read", e))?;
    Ok(out)
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The value of each base64 character (255: not one).
const VALUES: [u8; 256] = {
    let mut table = [255u8; 256];
    let mut i = 0;
    while i < 64 {
        table[ALPHABET[i] as usize] = i as u8;
        i += 1;
    }
    table
};

/// Standard base64 (RFC 4648, padding optional) to bytes.
pub fn decode_base64(text: &str) -> Result<Vec<u8>, SbError> {
    let bad = || SbError::invalid_input("data_base64 is not standard base64.");
    let text = text.trim().trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.bytes() {
        let v = match VALUES[b as usize] { 255 => return Err(bad()), v => u32::from(v) };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if bits >= 6 || acc != 0 {
        return Err(bad());
    }
    Ok(out)
}

/// Bytes to standard base64 with padding.
pub fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}
