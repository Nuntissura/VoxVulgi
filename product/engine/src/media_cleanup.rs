use crate::paths::AppPaths;
use crate::{root_rebind, EngineError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
};

#[cfg(not(feature = "surreal_only"))]
#[path = "media_cleanup_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

const HASH_WINDOW_BYTES: usize = 64 * 1024;

#[cfg(test)]
thread_local! {
    static FORCE_CLEANUP_APPLY_COMPENSATION_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
static CLEANUP_HASH_IO_TEST_HOOK: std::sync::OnceLock<
    std::sync::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
fn run_cleanup_hash_io_test_hook() {
    let hook = CLEANUP_HASH_IO_TEST_HOOK
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("cleanup hash hook lock")
        .clone();
    if let Some(hook) = hook {
        hook();
    }
}

#[cfg(not(test))]
fn run_cleanup_hash_io_test_hook() {}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupRun {
    pub id: String,
    pub roots: Vec<String>,
    pub quarantine_root: Option<String>,
    pub status: String,
    pub stage: String,
    pub files_scanned: usize,
    pub bytes_scanned: u64,
    pub duplicate_groups: usize,
    pub reclaimable_bytes: u64,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupAdvanceSummary {
    pub run: MediaCleanupRun,
    pub processed_files: usize,
    pub remaining_inventory_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupGroup {
    pub group_id: String,
    pub full_sha256: String,
    pub size_bytes: u64,
    pub member_count: usize,
    pub keeper_path: String,
    pub keeper_library_item_id: Option<String>,
    pub reclaimable_bytes: u64,
    pub decision: String,
    pub members: Vec<MediaCleanupGroupMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupGroupMember {
    pub path: String,
    pub library_item_id: Option<String>,
    pub media_id: Option<String>,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupApplySummary {
    pub run_id: String,
    pub approved_groups: usize,
    pub applied_actions: usize,
    pub failed_actions: usize,
    pub bytes_quarantined: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupReconciliationCandidate {
    pub candidate_id: String,
    pub kind: String,
    pub physical_path: Option<String>,
    pub library_item_id: Option<String>,
    pub library_path: Option<String>,
    pub evidence_kind: String,
    pub evidence_value: Option<String>,
    pub disposition: String,
    pub destination_library_item_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupReconciliationSummary {
    pub run_id: String,
    pub candidates: Vec<MediaCleanupReconciliationCandidate>,
    pub deterministic_relinks: usize,
    pub physical_files_to_index: usize,
    pub review_only: usize,
    pub applied: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaCleanupVariant {
    pub variant_id: String,
    pub service: String,
    pub media_id: String,
    pub member_paths: Vec<String>,
    pub evidence: serde_json::Value,
    pub status: String,
}

#[derive(Debug, Clone)]
pub(crate) struct CleanupFileRow {
    pub(crate) path: String,
    pub(crate) size_bytes: i64,
    pub(crate) modified_ms: i64,
    pub(crate) file_identity: Option<String>,
    pub(crate) library_item_id: Option<String>,
    pub(crate) media_id: Option<String>,
}

#[derive(Debug, Clone)]
struct InventoriedFile {
    path: String,
    size_bytes: i64,
    modified_ms: i64,
    file_identity: Option<String>,
    library_item_id: Option<String>,
    media_id: Option<String>,
}

#[derive(Debug, Clone)]
struct CleanupDatabaseSnapshot {
    size_bytes: i64,
    modified_ms: i64,
    file_identity: Option<String>,
    state: String,
}

struct PreparedReconciliationCandidate {
    candidate_id: String,
    kind: String,
    physical_path: Option<String>,
    library_item_id: Option<String>,
    library_path: Option<String>,
    evidence_kind: String,
    evidence_value: Option<String>,
    disposition: String,
}

#[derive(Default)]
struct PreparedReconciliation {
    media_ids: Vec<(String, String)>,
    candidates: Vec<PreparedReconciliationCandidate>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct CleanupRelinkJournal {
    pub(crate) version: u8,
    #[serde(default)]
    pub(crate) media_ids: Vec<String>,
    #[serde(default)]
    pub(crate) source_library_media_path: Option<String>,
    #[serde(default)]
    pub(crate) source_library_paths: Vec<CleanupLibraryPathJournal>,
    #[serde(default)]
    pub(crate) identities: Vec<CleanupIdentityRelinkJournal>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct CleanupLibraryPathJournal {
    pub(crate) library_item_id: String,
    pub(crate) original_media_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct CleanupIdentityRelinkJournal {
    pub(crate) service: String,
    pub(crate) media_id: String,
    pub(crate) source_library_item_id: String,
}

pub(crate) fn stable_cleanup_candidate_id(run_id: &str, physical_path: &str, item_id: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(run_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(normalize_path_key(physical_path).as_bytes());
    hasher.update(b"\0");
    hasher.update(item_id.unwrap_or_default().as_bytes());
    format!("reconcile-{}", &hex::encode(hasher.finalize())[..24])
}

pub(crate) fn media_filename_key(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

pub(crate) fn youtube_id_from_media_filename(path: &str) -> Option<String> {
    let stem = Path::new(path).file_stem()?.to_str()?.trim();
    let terminal = stem.strip_suffix(']').unwrap_or(stem);
    if terminal.len() < 11 || !terminal.is_char_boundary(terminal.len() - 11) {
        return None;
    }
    let candidate = &terminal[terminal.len() - 11..];
    if !candidate
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
    {
        return None;
    }
    let prefix = &terminal[..terminal.len() - 11];
    if prefix.is_empty()
        || prefix
            .chars()
            .last()
            .is_some_and(|character| !character.is_ascii_alphanumeric())
    {
        Some(candidate.to_string())
    } else {
        None
    }
}

pub(crate) fn path_identity_keys(paths: &AppPaths, path: &str) -> Vec<String> {
    let mut keys = vec![normalize_path_key(path)];
    if let Ok(resolved) = root_rebind::resolve_active_alias_path(paths, Path::new(path), false) {
        keys.push(normalize_path_key(&resolved.to_string_lossy()));
    }
    if let Ok(canonical) = Path::new(path).canonicalize() {
        keys.push(normalize_path_key(&canonical.to_string_lossy()));
    }
    keys.sort();
    keys.dedup();
    keys
}

pub(crate) fn path_within_roots(paths: &AppPaths, candidate: &str, roots: &[String]) -> bool {
    let candidate_keys = path_identity_keys(paths, candidate);
    roots.iter().any(|root| {
        path_identity_keys(paths, root).iter().any(|root_key| {
            candidate_keys.iter().any(|candidate_key| {
                candidate_key == root_key || candidate_key.starts_with(&(root_key.clone() + "\\"))
            })
        })
    })
}

#[cfg(windows)]
pub(crate) fn native_file_identity(path: &Path) -> Result<String> {
    let file = File::open(path)?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let succeeded =
        unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info as *mut _) };
    if succeeded == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(format!(
        "windows:{:08x}:{:08x}{:08x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
    ))
}

#[cfg(unix)]
pub(crate) fn native_file_identity(path: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)?;
    Ok(format!("unix:{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn native_file_identity(path: &Path) -> Result<String> {
    let canonical = path.canonicalize()?;
    let metadata = std::fs::metadata(&canonical)?;
    Ok(format!(
        "fallback:{}:{}:{}",
        canonical.to_string_lossy(),
        metadata.len(),
        modified_ms(&metadata)
    ))
}

fn restore_source_after_failed_cleanup_apply(
    quarantine: &Path,
    source: &Path,
    expected_size: i64,
    expected_sha256: &str,
) -> Result<()> {
    #[cfg(test)]
    if FORCE_CLEANUP_APPLY_COMPENSATION_FAILURE.with(|flag| flag.get()) {
        return Err(EngineError::InstallFailed(
            "forced cleanup apply compensation failure".to_string(),
        ));
    }
    move_verified(quarantine, source, expected_size, expected_sha256)
}

pub(crate) fn parse_cleanup_relink_journal(value: &str) -> Result<CleanupRelinkJournal> {
    if let Ok(journal) = serde_json::from_str::<CleanupRelinkJournal>(value) {
        return Ok(journal);
    }
    let media_ids = serde_json::from_str::<Vec<String>>(value)?;
    Ok(CleanupRelinkJournal {
        version: 0,
        media_ids,
        source_library_media_path: None,
        source_library_paths: Vec::new(),
        identities: Vec::new(),
    })
}

pub(crate) fn move_verified(source: &Path, destination: &Path, size_bytes: i64, sha256: &str) -> Result<()> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(source, destination).is_err() {
        let partial = destination.with_extension("partial");
        let mut input = File::open(source)?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&partial)?;
        std::io::copy(&mut input, &mut output)?;
        output.flush()?;
        output.sync_all()?;
        verify_path(&partial, size_bytes, sha256)?;
        std::fs::rename(&partial, destination)?;
        verify_path(destination, size_bytes, sha256)?;
        std::fs::remove_file(source)?;
    } else if let Err(error) = verify_path(destination, size_bytes, sha256) {
        let _ = std::fs::rename(destination, source);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn verify_path(path: &Path, size_bytes: i64, sha256: &str) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(EngineError::InstallFailed(format!(
            "cleanup verification requires a regular file: {}",
            path.to_string_lossy()
        )));
    }
    let expected_size = u64::try_from(size_bytes).unwrap_or(0);
    if metadata.len() != expected_size {
        return Err(EngineError::SizeMismatch {
            path: path.to_path_buf(),
            expected: expected_size,
            actual: metadata.len(),
        });
    }
    let actual = full_sha256(path)?;
    if actual != sha256 {
        return Err(EngineError::HashMismatch {
            path: path.to_path_buf(),
            expected: sha256.to_string(),
            actual,
        });
    }
    Ok(())
}

pub(crate) fn files_have_identical_bytes(left: &Path, right: &Path) -> Result<bool> {
    let left_metadata = std::fs::metadata(left)?;
    let right_metadata = std::fs::metadata(right)?;
    if left_metadata.len() != right_metadata.len() {
        return Ok(false);
    }
    let mut left_reader = BufReader::new(File::open(left)?);
    let mut right_reader = BufReader::new(File::open(right)?);
    let mut left_buffer = [0_u8; HASH_WINDOW_BYTES];
    let mut right_buffer = [0_u8; HASH_WINDOW_BYTES];
    loop {
        let left_read = read_filled_chunk(&mut left_reader, &mut left_buffer)?;
        let right_read = read_filled_chunk(&mut right_reader, &mut right_buffer)?;
        if left_read != right_read || left_buffer[..left_read] != right_buffer[..right_read] {
            return Ok(false);
        }
        if left_read == 0 {
            return Ok(true);
        }
    }
}

fn read_filled_chunk(reader: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0_usize;
    while filled < buffer.len() {
        let read = reader.read(&mut buffer[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

pub(crate) fn stable_variant_id(run_id: &str, service: &str, media_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(run_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(service.as_bytes());
    hasher.update(b"\0");
    hasher.update(media_id.as_bytes());
    format!("variant-{}", &hex::encode(hasher.finalize())[..24])
}

fn staged_hashes(
    path: &Path,
    expected_size: i64,
    expected_modified_ms: i64,
    include_full: bool,
) -> Result<(String, String, String)> {
    run_cleanup_hash_io_test_hook();
    let metadata = std::fs::metadata(path)?;
    if i64::try_from(metadata.len()).unwrap_or(i64::MAX) != expected_size
        || modified_ms(&metadata) != expected_modified_ms
    {
        return Err(EngineError::InstallFailed(format!(
            "file changed after inventory: {}",
            path.to_string_lossy()
        )));
    }
    let mut file = File::open(path)?;
    let prefix = hash_window(&mut file, 0, metadata.len())?;
    let suffix_offset = metadata.len().saturating_sub(HASH_WINDOW_BYTES as u64);
    let suffix = hash_window(&mut file, suffix_offset, metadata.len())?;
    let full = if include_full {
        full_sha256(path)?
    } else {
        String::new()
    };
    Ok((prefix, suffix, full))
}

pub(crate) fn staged_hashes_with_snapshot_cache(
    row: &CleanupFileRow,
    include_full: bool,
    cached: Option<&(Option<String>, Option<String>, Option<String>)>,
) -> Result<(String, String, String)> {
    let metadata = std::fs::metadata(&row.path)?;
    if i64::try_from(metadata.len()).unwrap_or(i64::MAX) != row.size_bytes
        || modified_ms(&metadata) != row.modified_ms
    {
        return Err(EngineError::InstallFailed(format!(
            "file changed after inventory: {}",
            row.path
        )));
    }
    if row.file_identity.as_deref() != native_file_identity(Path::new(&row.path)).ok().as_deref() {
        return Err(EngineError::InstallFailed(format!(
            "file identity changed after inventory: {}",
            row.path
        )));
    }
    if let Some((Some(prefix), Some(suffix), full)) = cached {
        if !include_full {
            return Ok((prefix.clone(), suffix.clone(), String::new()));
        }
        if let Some(full) = full {
            return Ok((prefix.clone(), suffix.clone(), full.clone()));
        }
    }
    staged_hashes(
        Path::new(&row.path),
        row.size_bytes,
        row.modified_ms,
        include_full,
    )
}

type DigestCacheSnapshot = HashMap<String, (Option<String>, Option<String>, Option<String>)>;

fn hash_snapshot_changed(path: &str) -> EngineError {
    EngineError::InstallFailed(format!(
        "cleanup hash snapshot changed before publication: {path}; retry"
    ))
}

fn hash_window(file: &mut File, offset: u64, size: u64) -> Result<String> {
    file.seek(SeekFrom::Start(offset))?;
    let count = size.saturating_sub(offset).min(HASH_WINDOW_BYTES as u64) as usize;
    let mut buffer = vec![0_u8; count];
    file.read_exact(&mut buffer)?;
    Ok(hex::encode(Sha256::digest(buffer)))
}

fn full_sha256(path: &Path) -> Result<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(1024 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub(crate) fn paths_overlap(paths: &AppPaths, root: &Path, quarantine: &Path) -> bool {
    let root_keys = path_identity_keys(paths, &root.to_string_lossy());
    let quarantine_keys = path_identity_keys(paths, &quarantine.to_string_lossy());
    root_keys.iter().any(|root_key| {
        quarantine_keys.iter().any(|quarantine_key| {
            quarantine_key == root_key
                || quarantine_key.starts_with(&(root_key.clone() + "\\"))
                || root_key.starts_with(&(quarantine_key.clone() + "\\"))
        })
    })
}

pub(crate) fn normalize_path_key(path: &str) -> String {
    let mut value = path.trim().replace('/', "\\");
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        value = format!(r"\\{rest}");
    } else if let Some(rest) = value.strip_prefix(r"\\?\") {
        value = rest.to_string();
    }
    value.to_ascii_lowercase()
}

fn paths_equivalent(left: &str, right: &str) -> bool {
    if normalize_path_key(left) == normalize_path_key(right) {
        return true;
    }
    let Ok(left) = Path::new(left).canonicalize() else {
        return false;
    };
    let Ok(right) = Path::new(right).canonicalize() else {
        return false;
    };
    normalize_path_key(&left.to_string_lossy()) == normalize_path_key(&right.to_string_lossy())
}

pub(crate) fn paths_equivalent_with_aliases(paths: &AppPaths, left: &str, right: &str) -> bool {
    let left = root_rebind::resolve_active_alias_path(paths, Path::new(left), false)
        .unwrap_or_else(|_| PathBuf::from(left));
    let right = root_rebind::resolve_active_alias_path(paths, Path::new(right), false)
        .unwrap_or_else(|_| PathBuf::from(right));
    paths_equivalent(&left.to_string_lossy(), &right.to_string_lossy())
}

pub(crate) fn is_media_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|value| value.to_str())
            .map(|value| value.to_ascii_lowercase())
            .as_deref(),
        Some(
            "mp4"
                | "mkv"
                | "webm"
                | "mov"
                | "avi"
                | "m4v"
                | "ts"
                | "mpg"
                | "mpeg"
                | "mp3"
                | "m4a"
                | "flac"
                | "wav"
                | "ogg"
        )
    )
}

pub(crate) fn modified_ms(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| i64::try_from(value.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| i64::try_from(value.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_overlap_gate_resolves_existing_path_aliases() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app_data"));
        let root = dir.path().join("media");
        let quarantine = root.join("quarantine");
        let alias_parent = dir.path().join("alias_parent");
        std::fs::create_dir_all(&quarantine).expect("quarantine");
        std::fs::create_dir_all(&alias_parent).expect("alias parent");
        let aliased_root = alias_parent.join("..").join("media");
        assert!(paths_overlap(&paths, &aliased_root, &quarantine));
    }

    #[test]
    fn cleanup_overlap_gate_resolves_active_root_rebind_aliases() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app_data"));
        paths.ensure_dirs().expect("app dirs");
        let physical_root = dir.path().join("media");
        let historical_root = dir.path().join("historical_media");
        std::fs::create_dir_all(&physical_root).expect("physical root");
        let mut aliases = root_rebind::RootAliasesConfig::default();
        aliases.aliases.push(root_rebind::RootAliasRecord {
            id: "cleanup-overlap".to_string(),
            from_root: historical_root.to_string_lossy().to_string(),
            to_root: physical_root.to_string_lossy().to_string(),
            verified_at_ms: 1,
            status: "active".to_string(),
            receipt_path: "fixture.json".to_string(),
        });
        std::fs::write(
            paths.root_aliases_config_path(),
            serde_json::to_vec_pretty(&aliases).expect("serialize aliases"),
        )
        .expect("write aliases");

        assert!(paths_overlap(
            &paths,
            &physical_root,
            &historical_root.join("quarantine")
        ));
    }

    #[test]
    fn youtube_filename_identity_accepts_all_letter_ids_and_prefers_trailing_token() {
        assert_eq!(
            youtube_id_from_media_filename("HelloWorldX - ABCDEFGHIJK.mkv").as_deref(),
            Some("ABCDEFGHIJK")
        );
        assert_eq!(
            youtube_id_from_media_filename("managed_title_ABCDEFGHIJK.mkv").as_deref(),
            Some("ABCDEFGHIJK")
        );
        assert_eq!(
            youtube_id_from_media_filename("managed_title_[ABCDEFGHIJK].mkv").as_deref(),
            Some("ABCDEFGHIJK")
        );
        assert_eq!(
            youtube_id_from_media_filename("ABCDEFGHIJK unrelated title.mkv"),
            None,
            "an arbitrary earlier 11-character word is not canonical identity evidence"
        );
    }

    #[test]
    fn cleanup_path_identity_gate_resolves_existing_aliases() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app_data"));
        let media = dir.path().join("media");
        let alias_parent = dir.path().join("alias_parent");
        std::fs::create_dir_all(&media).expect("media");
        std::fs::create_dir_all(&alias_parent).expect("alias parent");
        let physical = media.join("same.mkv");
        std::fs::write(&physical, b"same bytes").expect("media file");
        let alias = alias_parent.join("..").join("media").join("same.mkv");
        assert!(paths_equivalent_with_aliases(
            &paths,
            &physical.to_string_lossy(),
            &alias.to_string_lossy()
        ));
    }

    #[test]
    fn cleanup_relink_journal_reads_legacy_actions() {
        let journal =
            parse_cleanup_relink_journal(r#"["legacy-media-id"]"#).expect("legacy journal");
        assert_eq!(journal.version, 0);
        assert_eq!(journal.media_ids, vec!["legacy-media-id"]);
        assert_eq!(journal.source_library_media_path, None);
    }

}
