//! register_by_hash (decision register-by-hash, VV-0356-TD-053): a file already at its hash path
//! becomes a library item once. Known hash -> Known; an existing library item with that path ->
//! Linked; else the engine's local import without the Localization workspace or batch automation
//! -> Registered; then the hash is written through the save sequence (journal kind item.hash).
//! The import runs outside the save gate. WP-0365: reached from `sourcebook.adopt.start` through
//! `AdoptHost::register` (adopt.rs) and from restore.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_kernel::{ErrorCode, SbError};

use crate::port_ext::{engine_error, read_last};
use crate::{items, Host};

pub struct RegisterFile {
    pub path: PathBuf,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug)]
pub enum RegisterOutcome {
    Known { item_id: String },
    Linked { item_id: String },
    Registered { item_id: String },
    Failed { path: PathBuf, error: SbError },
}

/// The library row of a known hash whose library item still exists.
const KNOWN_HASH_SQL: &str = "\
LET $known = SELECT VALUE item_id FROM sb_item WHERE hash = $hash;
SELECT VALUE vv_id FROM $known.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE LIMIT 1;";

/// Library items by lowercase path through idx_vv_library_import_path (paths sent with a `~`
/// prefix, as the engine's import match does, so no text is read as a record id).
const PATH_MATCH_SQL: &str = "\
LET $paths = $bound.map(|$path| string::slice($path, 1));
SELECT vv_id AS id, media_path FROM library_item WHERE media_path.?.lowercase() IN $paths;";

#[derive(Deserialize)]
struct PathMatch {
    id: String,
    media_path: String,
}

pub(crate) fn ordinary(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => text.into_owned(),
    }
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// One registration per hash at a time in this process.
struct Flight<'a> {
    host: &'a Host,
    hash: String,
}

impl<'a> Flight<'a> {
    fn begin(host: &'a Host, hash: &str) -> Flight<'a> {
        let (lock, freed) = &host.flights;
        let mut busy = lock.lock().unwrap_or_else(|p| p.into_inner());
        while busy.contains(hash) {
            busy = freed.wait(busy).unwrap_or_else(|p| p.into_inner());
        }
        busy.insert(hash.to_owned());
        Flight { host, hash: hash.to_owned() }
    }
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        let (lock, freed) = &self.host.flights;
        lock.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.hash);
        freed.notify_all();
    }
}

pub(crate) fn register_one(host: &Host, store: &SurrealTrial, paths: &AppPaths, file: &RegisterFile, write_hash: bool) -> Result<RegisterOutcome, SbError> {
    let hash = file.sha256.trim().to_ascii_lowercase();
    if !is_sha256(&hash) {
        return Err(SbError::invalid_input("Send the file's SHA-256 as 64 hex characters."));
    }
    let _flight = Flight::begin(host, &hash);
    let known: Vec<String> = read_last(host.port(), KNOWN_HASH_SQL, json!({"hash": hash}))?;
    if let Some(item_id) = known.into_iter().next() {
        return Ok(RegisterOutcome::Known { item_id });
    }
    let canonical = file.path.canonicalize()
        .map_err(|e| SbError::new(ErrorCode::NotFound, format!("The file to register is not readable ({e}).")))?;
    let size = std::fs::metadata(&canonical).map(|m| m.len()).unwrap_or(u64::MAX);
    if size != file.size {
        return Err(SbError::invalid_input(format!("The file has {size} bytes, not the {} sent; hash it again.", file.size)));
    }
    let mut candidates = vec![canonical.to_string_lossy().into_owned()];
    let plain = ordinary(&canonical);
    if !candidates[0].eq_ignore_ascii_case(&plain) {
        candidates.push(plain);
    }
    let bound: Vec<String> = candidates.iter().map(|path| format!("~{}", path.to_lowercase())).collect();
    let matches: Vec<PathMatch> = read_last(host.port(), PATH_MATCH_SQL, json!({"bound": bound}))?;
    let linked = candidates.iter().find_map(|candidate| {
        matches.iter().find(|m| m.media_path.eq_ignore_ascii_case(candidate)).map(|m| m.id.clone())
    });
    let outcome = match linked {
        Some(item_id) => RegisterOutcome::Linked { item_id },
        None => {
            let job = store.desktop_import_local_file(paths, &candidates[0], false, false).map_err(engine_error)?;
            let item_id = job.item_id.ok_or_else(|| SbError::new(ErrorCode::StoreRefused, "The import finished without a library item; check Diagnostics."))?;
            RegisterOutcome::Registered { item_id }
        }
    };
    let item_id = match &outcome {
        RegisterOutcome::Linked { item_id } | RegisterOutcome::Registered { item_id } | RegisterOutcome::Known { item_id } => item_id.clone(),
        RegisterOutcome::Failed { .. } => unreachable!(),
    };
    if write_hash { items::hash_set(host, &item_id, &hash)?; } // a bring-in writes item.hash per chunk (VV-0365-TD-050)
    Ok(outcome)
}

/// Registers each file (already at its hash path, with its SHA-256 and size) and writes its hash
/// (restore; a bring-in calls `register_one` without the hash write, VV-0365-TD-050).
pub fn register_by_hash(host: &Host, store: &SurrealTrial, paths: &AppPaths, files: &[RegisterFile]) -> Vec<RegisterOutcome> {
    files.iter().map(|file| register_one(host, store, paths, file, true)
        .unwrap_or_else(|error| RegisterOutcome::Failed { path: file.path.clone(), error }))
        .collect()
}
