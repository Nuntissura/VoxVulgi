use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{ManualDeletedRedownloadReceipt, ManualDeletedRedownloadResult};
use crate::library::{
    bounded_storage_inspection, canonical_media_source, preserve_archive_posters, CanonicalMediaSource,
    LibraryFileDeletePlanFile, LibraryFileDeleteReceipt, LibraryFileDeleteResult, LibraryFileDeleteStorage,
    MediaPathObservation,
};
use crate::surreal_media_observation::{MediaProbeStart, ObservedMediaPath};
use crate::paths::AppPaths;
use crate::root_rebind::{load_root_aliases, resolve_active_alias_path, resolve_alias_path, RootAliasRecord};
use crate::surreal_copy_destination::copied_destination_binding;
// Copies, rehearsals and installed-profile proofs keep their worker-output rules; only the
// installed profile (managed runtime outside the profile) acts on the library's own files.
use crate::surreal_desktop_localization::self_contained_profile;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

use super::{cleanup::{replacement_job, ADMIT_REPLACEMENT_JOB, INSTALLED_REPLACEMENT_TICKET}, decode_projection};

mod identity;
mod plan;

const RESERVE: &str = r#"
BEGIN TRANSACTION;
LET $item = type::record('library_item', $item_id);
LET $path = string::slice($stored_path, 1);
IF $item.media_path != $path OR $item.file_status NOT IN ['available', 'delete_pending']
    OR ($item.native_delete_follower_of ?? NULL) != NULL {
    THROW 'Media changed before deletion';
};
LET $was_pending = $item.file_status = 'delete_pending';
-- The media of a record known only by its address is tied to the record before its file goes, so
-- every lane finds the deletion and none downloads it again.
FOR $source IN $sources {
    LET $media_id = string::slice($source.media, 1);
    LET $identity = type::record('media_source_identity', string::concat($source.service, '__', $media_id));
    IF ($identity.library_item_id ?? '') = '' {
        UPSERT $identity SET service = $source.service, media_id = $media_id,
            canonical_url = canonical_url ?? string::slice($source.url, 1), library_item_id = $source.item_id,
            created_at_ms = created_at_ms ?? $now, updated_at_ms = $now RETURN NONE;
    };
};
-- Other records of the same file lose it too: every spelling of it, in lower case.
LET $same_lower = ($same_paths ?? []).map(|$same_path| string::slice($same_path, 1));
LET $same_file = SELECT VALUE vv_id FROM library_item WHERE media_path.?.lowercase() IN $same_lower
    AND vv_id != $item_id AND file_status IN ['available', 'delete_pending'];
IF array::len($same_file) != array::len($expected_siblings)
    OR array::len($same_file.filter(|$id| $id NOT IN $expected_siblings)) > 0 {
    THROW 'The records sharing this file changed before deletion';
};
LET $item_ids = array::concat([$item.vv_id], $same_file);
LET $direct_jobs = SELECT VALUE vv_id FROM job WHERE item_id IN $item_ids AND status IN ['queued', 'running'];
LET $active_jobs = SELECT VALUE active_job_id FROM media_source_identity WHERE library_item_id IN $item_ids;
LET $provider_jobs = SELECT VALUE job_id FROM provider_subscription_item WHERE library_item_id IN $item_ids;
LET $jobs = array::distinct(array::flatten([$direct_jobs, $active_jobs, $provider_jobs]))
    .filter(|$id| $id != NONE AND $id != NULL).map(|$id| type::record('job', $id));
LET $running = SELECT VALUE vv_id FROM $jobs WHERE status = 'running' LIMIT 1;
IF array::len($running) > 0 { THROW 'Media is in use by a running job'; };
UPDATE $jobs SET status = 'canceled', finished_at_ms = $now,
    error = '[operator-delete-wp0284] selected canonical media was deleted by the operator'
    WHERE status = 'queued' RETURN NONE;
UPDATE media_source_identity SET active_job_id = NULL, repair_state = 'operator_deleted', updated_at_ms = $now
    WHERE library_item_id = $item_id RETURN NONE;
LET $siblings = $same_file.map(|$id| type::record('library_item', $id));
UPDATE $siblings SET file_status = 'delete_pending', file_status_changed_at_ms = $now,
    file_status_change_source = 'operator', file_delete_method = $mode,
    file_redownload_authorized_job_id = NULL, native_delete_nonce = $nonce, native_delete_follower_of = $item_id
    WHERE file_status = 'available' OR native_delete_follower_of = $item_id RETURN NONE;
UPDATE $item SET file_status = 'delete_pending', file_status_changed_at_ms = $now,
    file_status_change_source = 'operator', file_delete_method = $mode,
    file_redownload_authorized_job_id = NULL, native_delete_nonce = $nonce RETURN NONE;
RETURN { reserved: true, was_pending: $was_pending };
COMMIT;
"#;

/// A `delete_pending` record without a reservation: its media is tied to it, as `RESERVE` does.
const ADOPT: &str = r#"
BEGIN TRANSACTION;
LET $adopted = UPDATE type::record('library_item', $item_id) SET native_delete_nonce = $nonce
    WHERE file_status = 'delete_pending' AND (native_delete_nonce ?? NULL) = NULL RETURN AFTER;
IF array::len($adopted) = 1 AND $source != NULL {
    LET $media_id = string::slice($source.media, 1);
    LET $identity = type::record('media_source_identity', string::concat($source.service, '__', $media_id));
    IF ($identity.library_item_id ?? '') = '' {
        UPSERT $identity SET service = $source.service, media_id = $media_id,
            canonical_url = canonical_url ?? string::slice($source.url, 1), library_item_id = $item_id,
            repair_state = 'operator_deleted', created_at_ms = created_at_ms ?? $now, updated_at_ms = $now RETURN NONE;
    };
};
COMMIT;
"#;

const REOPEN: &str = r#"
BEGIN TRANSACTION;
LET $item = type::record('library_item', $item_id);
LET $changed = UPDATE $item SET file_status = 'available', file_status_changed_at_ms = $now,
    file_status_change_source = 'operator', file_delete_method = NULL, native_delete_nonce = NONE
    WHERE file_status = 'delete_pending' AND native_delete_nonce = $nonce RETURN AFTER;
IF array::len($changed) = 1 {
    LET $followers = SELECT VALUE id FROM library_item WITH INDEX idx_vv_library_status_created
        WHERE file_status = 'delete_pending' AND native_delete_follower_of = $item_id AND native_delete_nonce = $nonce;
    UPDATE $followers SET file_status = 'available', file_status_changed_at_ms = $now,
        file_status_change_source = 'operator', file_delete_method = NULL, native_delete_nonce = NONE,
        native_delete_follower_of = NONE RETURN NONE;
    UPDATE media_source_identity SET repair_state = 'ready', updated_at_ms = $now
        WHERE library_item_id = $item_id RETURN NONE;
};
COMMIT;
"#;

const FINALIZE: &str = r#"
BEGIN TRANSACTION;
LET $item = type::record('library_item', $item_id);
IF $item.file_status != 'delete_pending' OR $item.native_delete_nonce != $nonce {
    THROW 'Media delete reservation changed';
};
-- Table scans stay at top level: SurrealDB 4.0.1 runs them far slower inside FOR or closures.
LET $observation_paths = array::distinct($literal_paths.map(|$path_input| string::slice($path_input, 1)));
LET $invalidated = UPDATE media_availability_observation SET invalidated_at_ms = $now, next_refresh_at_ms = 0
    WHERE path IN $observation_paths RETURN VALUE path;
FOR $path IN $observation_paths {
    IF $path NOT IN $invalidated {
        CREATE media_availability_observation SET path = $path, state = 'unreachable',
            observed_at_ms = 0, source = 'invalidated', duration_ms = 0, next_refresh_at_ms = 0,
            invalidated_at_ms = $now RETURN NONE;
    };
};
LET $history = SELECT VALUE vv_id FROM library_removal_history ORDER BY vv_id DESC LIMIT 1;
LET $removal_id = ($history[0] ?? 0) + 1;
CREATE type::record('library_removal_history', <string> $removal_id) SET vv_id = $removal_id,
    item_id = $item_id, title = $item.title, media_path = $item.media_path, removed_at_ms = $now,
    delete_method = $mode RETURN NONE;
-- The same file under another record is gone as well; that record and its media are not left as
-- if it were still there.
LET $same_lower = ($same_paths ?? []).map(|$same_path| string::slice($same_path, 1));
LET $same_file = SELECT id, vv_id, title, media_path FROM library_item
    WHERE (media_path.?.lowercase() IN $same_lower
        OR (native_delete_follower_of = $item_id AND native_delete_nonce = $nonce)) AND vv_id != $item_id
        AND file_status IN ['available', 'delete_pending'];
-- The subscriptions that listed the media of those records, for their removal history.
LET $other_identities = SELECT library_item_id, service, media_id FROM media_source_identity
    WHERE library_item_id IN $same_file.vv_id;
LET $other_members = SELECT service, media_id, source_subscription_id FROM media_source_membership
    WHERE media_id IN $other_identities.media_id;
FOR $index IN 0..array::len($same_file) {
    LET $other = $same_file[$index];
    LET $other_removal = $removal_id + 1 + $index;
    CREATE type::record('library_removal_history', <string> $other_removal) SET vv_id = $other_removal,
        item_id = $other.vv_id, title = $other.title, media_path = $other.media_path, removed_at_ms = $now,
        delete_method = $mode RETURN NONE;
    LET $other_keys = $other_identities.filter(|$identity| $identity.library_item_id = $other.vv_id)
        .map(|$identity| [$identity.service, $identity.media_id]);
    LET $other_lists = array::distinct($other_members.filter(|$row| [$row.service, $row.media_id] IN $other_keys)
        .map(|$row| $row.source_subscription_id));
    FOR $other_list IN $other_lists {
        IF $other_list != NONE AND $other_list != NULL {
            CREATE library_removal_history_source SET removal_id = $other_removal, subscription_id = $other_list RETURN NONE;
        };
    };
    UPDATE $other.id SET file_status = 'operator_deleted', file_status_changed_at_ms = $now,
        file_status_change_source = 'operator', file_delete_method = $mode, native_delete_nonce = NONE,
        native_delete_follower_of = NONE, file_redownload_authorized_job_id = NULL RETURN NONE;
};
LET $same_file_ids = $same_file.vv_id;
UPDATE media_source_identity SET active_job_id = NULL, repair_state = 'operator_deleted', updated_at_ms = $now
    WHERE library_item_id IN $same_file_ids RETURN NONE;
LET $identities = SELECT service, media_id FROM media_source_identity WHERE library_item_id = $item_id;
LET $identity_keys = $identities.map(|$identity| [$identity.service, $identity.media_id]);
LET $member_rows = SELECT service, media_id, source_subscription_id FROM media_source_membership
    WHERE media_id IN $identities.media_id;
LET $memberships = $member_rows.filter(|$row| [$row.service, $row.media_id] IN $identity_keys)
    .map(|$row| $row.source_subscription_id);
FOR $subscription_id IN array::distinct($memberships) {
    IF $subscription_id != NONE AND $subscription_id != NULL {
        CREATE library_removal_history_source SET removal_id = $removal_id, subscription_id = $subscription_id RETURN NONE;
    };
};
UPDATE $item SET file_status = 'operator_deleted', file_status_changed_at_ms = $now,
    file_status_change_source = 'operator', file_delete_method = $mode, native_delete_nonce = NONE RETURN NONE;
RETURN { deleted: true };
COMMIT;
"#;

const REDOWNLOAD_SCOPE: &str = r#"
LET $item_record = type::record('library_item', $item_id);
LET $item = SELECT title, media_path, file_status, file_redownload_authorized_job_id FROM ONLY $item_record;
LET $identities = SELECT media_id, canonical_url, active_job_id FROM media_source_identity
    WHERE service = 'youtube' AND library_item_id = $item_id
    ORDER BY updated_at_ms DESC, media_id ASC LIMIT 1;
LET $identity = $identities[0];
LET $target = string::concat('download_direct_url:youtube:', $identity.media_id ?? '');
LET $previous = SELECT * FROM job WHERE target_key = $target LIMIT 2;
LET $prior = $previous[0];
LET $excluded = SELECT VALUE vv_id FROM playlist_exclusion WHERE service = 'youtube' AND media_id = $identity.media_id
    AND (restored_at_ms = NONE OR restored_at_ms = NULL) LIMIT 1;
"#;

const REDOWNLOAD_CHECKS: &str = r#"
IF $item = NONE OR $identity = NONE OR $item.file_status != 'operator_deleted'
    OR $item.media_path != string::slice($literal_media_path, 1)
    OR $identity.canonical_url != string::slice($literal_source_url, 1) OR array::len($excluded) != 0 {
    THROW 'Deleted item, source identity or playlist exclusion changed before redownload';
};
IF $identity.active_job_id != NONE AND $identity.active_job_id != NULL AND $identity.active_job_id != $prior.vv_id {
    THROW 'Another job already owns the deleted item';
};
LET $authorized_job = IF $item.file_redownload_authorized_job_id != NONE AND $item.file_redownload_authorized_job_id != NULL {
    type::record('job', $item.file_redownload_authorized_job_id).status
} ELSE { NONE };
IF $authorized_job IN ['queued', 'running'] { THROW 'An explicit replacement is already active'; };
"#;

const REDOWNLOAD_LINKAGE: &str = r#"
LET $identity_record = type::record('media_source_identity', string::concat('youtube__', $identity.media_id));
UPDATE $identity_record SET active_job_id = $job_id, repair_state = 'downloading', updated_at_ms = $now RETURN NONE;
UPDATE $item_record SET file_redownload_authorized_job_id = $job_id RETURN NONE;
RETURN { queued: true };
"#;

#[derive(Deserialize)]
struct RedownloadContext {
    item: Option<RedownloadItem>,
    identity: Option<RedownloadIdentity>,
    previous: Vec<Value>,
    excluded: bool,
}

#[derive(Deserialize)]
struct RedownloadItem {
    title: String,
    media_path: String,
    file_status: String,
}

#[derive(Deserialize)]
struct RedownloadIdentity {
    media_id: String,
    canonical_url: String,
}

type DeleteKey = (PathBuf, String);
static IN_FLIGHT: OnceLock<Mutex<HashSet<DeleteKey>>> = OnceLock::new();

struct InFlight(DeleteKey);

impl InFlight {
    fn acquire(paths: &AppPaths, item_id: &str) -> Result<Self, String> {
        let key = (paths.base_dir.clone(), item_id.to_owned());
        let mut active = IN_FLIGHT.get_or_init(Default::default).lock().map_err(|_| "Media deletion is unavailable")?;
        if !active.insert(key.clone()) {
            return Err("This media file is already being deleted.".into());
        }
        Ok(Self(key))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Some(active) = IN_FLIGHT.get() {
            active.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&self.0);
        }
    }
}

fn owned_media_target(profile: &Path, stored: &Path) -> Result<(PathBuf, bool), String> {
    let outside = || "Only media created in this rehearsal's worker output can be deleted.".to_owned();
    let canonical_profile = profile.canonicalize().map_err(|_| outside())?;
    let canonical_root = canonical_profile.join("worker_media");
    let configured_root = profile.join("worker_media");
    let relative = stored.strip_prefix(&canonical_root).or_else(|_| stored.strip_prefix(&configured_root))
        .map_err(|_| outside())?;
    if relative.as_os_str().is_empty() || relative.components().any(|part| !matches!(part, Component::Normal(_))) {
        return Err(outside());
    }
    let root_metadata = fs::symlink_metadata(&canonical_root).map_err(|_| outside())?;
    if !root_metadata.is_dir() || is_path_link(&root_metadata)
        || canonical_root.canonicalize().map_err(|_| outside())? != canonical_root
    {
        return Err(outside());
    }
    let target = canonical_root.join(relative);
    let mut current = canonical_root;
    let mut components = relative.components().peekable();
    while let Some(part) = components.next() {
        current.push(part.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_path_link(&metadata) || current.canonicalize().map_err(|_| outside())? != current {
                    return Err(outside());
                }
                if components.peek().is_none() {
                    if !metadata.is_file() { return Err(outside()); }
                    return Ok((target, true));
                }
                if !metadata.is_dir() { return Err(outside()); }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok((target, false)),
            Err(error) => return Err(format!("Cannot inspect rehearsal media: {error}")),
        }
    }
    Ok((target, false))
}

fn single_absolute_file_path(path: &Path) -> bool {
    path.is_absolute() && path.file_name().is_some()
        && path.components().all(|part| !matches!(part, Component::ParentDir | Component::CurDir))
}

/// One spelling for the file a stored path names: through its active alias, without `\\?\` or
/// `\\?\UNC\`, a mapped drive as its share, either slash, any case. Storage is not asked.
pub(super) fn file_key(aliases: &[RootAliasRecord], stored: &str) -> String {
    file_key_with_mapping(aliases, stored, mapped_drive)
}

pub(super) fn file_key_with_mapping(
    aliases: &[RootAliasRecord], stored: &str, mut mapping: impl FnMut(u8) -> Option<String>,
) -> String {
    let stored = plain_windows_path(stored);
    let mapped = mapped_spelling(&stored, &mut mapping);
    if let Some((_, target)) = delete_alias_resolution(aliases, &stored, mapped.as_deref()).ok().flatten() {
        let target = plain_windows_path(&target);
        return mapped_spelling(&target, &mut mapping).unwrap_or(target).to_lowercase();
    }
    mapped.unwrap_or(stored).to_lowercase()
}

fn plain_windows_path(text: &str) -> String {
    let text = text.replace('/', "\\");
    let prefixed = |prefix: &str| text.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    if prefixed(r"\\?\UNC\") || prefixed(r"\\.\UNC\") { format!(r"\\{}", &text[8..]) }
    else if prefixed(r"\\?\") || prefixed(r"\\.\") { text[4..].to_owned() }
    else { text }
}

fn mapped_spelling(text: &str, mapping: impl FnOnce(u8) -> Option<String>) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if let Some(share) = mapping(bytes[0].to_ascii_uppercase()) {
            return Some(plain_windows_path(&format!("{}{}", share.trim_end_matches(['\\', '/']), &text[2..])));
        }
    }
    None
}

fn delete_alias_resolution(
    aliases: &[RootAliasRecord], stored: &str, mapped: Option<&str>,
) -> crate::Result<Option<(String, String)>> {
    if aliases.is_empty() { return Ok(None); }
    if let Some(target) = resolve_alias_path(aliases, stored)? {
        return Ok(Some((stored.to_owned(), target)));
    }
    if let Some(mapped) = mapped {
        return Ok(resolve_alias_path(aliases, mapped)?.map(|target| (mapped.to_owned(), target)));
    }
    Ok(None)
}

fn file_name_key(stored: &str) -> String {
    stored.replace('/', "\\").rsplit('\\').next().unwrap_or_default().to_lowercase()
}

fn source_binding(item_id: &str, source: CanonicalMediaSource) -> Value {
    json!({
        "item_id": item_id, "service": source.service,
        "media": format!("~{}", source.media_id), "url": format!("~{}", source.canonical_url),
    })
}

fn file_spellings(stored: &str, rows: &[plan::FileRecord]) -> Vec<String> {
    let mut spellings: Vec<_> = rows.iter().map(|row| format!("~{}", row.media_path.to_lowercase())).collect();
    spellings.push(format!("~{}", stored.to_lowercase()));
    spellings.sort();
    spellings.dedup();
    spellings
}

/// The share a drive letter is connected to, also while the connection is down. Nothing is asked
/// of the share itself.
#[cfg(all(windows, not(test)))]
pub(super) fn mapped_drive(letter: u8) -> Option<String> {
    use windows_sys::Win32::Foundation::{ERROR_CONNECTION_UNAVAIL, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    let local = [u16::from(letter), u16::from(b':'), 0];
    let mut remote = [0_u16; 1024];
    let mut length = remote.len() as u32;
    let status = unsafe { WNetGetConnectionW(local.as_ptr(), remote.as_mut_ptr(), &mut length) };
    if status != NO_ERROR && status != ERROR_CONNECTION_UNAVAIL { return None; }
    let end = remote.iter().position(|unit| *unit == 0).unwrap_or(remote.len());
    (end > 0).then(|| String::from_utf16_lossy(&remote[..end]))
}

#[cfg(all(not(windows), not(test)))]
pub(super) fn mapped_drive(_letter: u8) -> Option<String> {
    None
}

/// Tests never ask Windows: a drive is mapped only when a test says so.
#[cfg(test)]
pub(super) fn mapped_drive(letter: u8) -> Option<String> {
    DRIVES_FOR_TEST.lock().unwrap().iter().find(|(known, _)| *known == letter).map(|(_, share)| share.clone())
}

#[cfg(test)]
static DRIVES_FOR_TEST: Mutex<Vec<(u8, String)>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn drive_for_test(letter: u8, share: &str) {
    let mut known = DRIVES_FOR_TEST.lock().unwrap();
    known.retain(|(known, _)| *known != letter);
    known.push((letter, share.to_owned()));
}

/// The SQLite desktop's `library::resolve_media_path`, without its fallback to the historical
/// root: when an active alias owns the row's path and its target does not answer, the row's file
/// cannot be identified, so nothing may be deleted.
fn installed_row_location(paths: &AppPaths, row_media_path: &str) -> Result<PathBuf, String> {
    installed_row_authority(paths, row_media_path).map(|(target, _)| target)
}

fn installed_row_authority(paths: &AppPaths, row_media_path: &str) -> Result<(PathBuf, Option<PathBuf>), String> {
    let stored = Path::new(row_media_path);
    if row_media_path.trim() != row_media_path || row_media_path.contains('\0') || !single_absolute_file_path(stored) {
        return Err("the library row does not hold one absolute media file path; nothing was deleted".into());
    }
    let alias = |error: crate::EngineError| format!("verified media root alias could not be resolved: {error}");
    let aliases = load_root_aliases(paths).map_err(alias)?.aliases;
    let plain = plain_windows_path(row_media_path);
    let mapped = (!aliases.is_empty()).then(|| mapped_spelling(&plain, mapped_drive)).flatten();
    let Some((source, expected)) = delete_alias_resolution(&aliases, row_media_path, mapped.as_deref()).map_err(alias)? else {
        return Ok((stored.to_path_buf(), None));
    };
    let resolved = resolve_active_alias_path(paths, Path::new(&source), false).map_err(alias)?;
    if Path::new(&expected) != resolved || !single_absolute_file_path(&resolved) {
        // Unlike a read, a delete never falls back to the stored path: the copy there may be the old
        // one rather than the operator's file.
        return Err("storage is unreachable: the active drive alias for this library folder did not answer; \
                    the copy at the stored path may be the old one rather than your file, so nothing is deleted \
                    or settled until the alias target answers; file was not marked deleted".into());
    }
    let alias_root = crate::root_rebind::active_alias_target(paths, &source);
    Ok((resolved, alias_root))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum RowFile {
    Present(PathBuf, u64),
    Absent(PathBuf),
}

/// Installed profile: the single file a library row designates after alias resolution.
/// `Present` is an ordinary file reached only through ordinary folders. `Absent` means its
/// ordinary parent folder answered and holds no such entry. Every other state is refused.
pub(super) fn installed_row_file(paths: &AppPaths, row_media_path: &str) -> Result<RowFile, String> {
    installed_row_file_observed(paths, row_media_path).0
}

/// `installed_row_file` together with what its bounded probe observed for the row's stored path,
/// which the delete stores as the SQLite delete did (`observe_media_path_fresh`).
fn installed_row_file_observed(
    paths: &AppPaths, row_media_path: &str,
) -> (Result<RowFile, String>, Option<ObservedMediaPath>) {
    let (target, alias_root) = match installed_row_authority(paths, row_media_path) {
        Ok(target) => target,
        Err(error) => return (Err(error), None),
    };
    // Same bounded probe as the SQLite desktop, so a silent NAS cannot pin this command.
    let start = MediaProbeStart::begin(row_media_path);
    let observation = crate::media_probe::probe_media_path_under(target.clone(), alias_root.clone());
    let observed = Some(ObservedMediaPath::finish(row_media_path, observation, start));
    let result = match observation {
        MediaPathObservation::Unreachable => Err("storage is unreachable; file was not marked deleted".into()),
        MediaPathObservation::Slow => Err("storage probe was too slow; file was not marked deleted".into()),
        // The link and folder checks read storage again. They run on the probe pool under the
        // probe's limits, so storage that stops answering after the probe cannot pin the command.
        MediaPathObservation::Present | MediaPathObservation::Missing => {
            match bounded_storage_inspection(move || inspect_row_file(target, alias_root.as_deref())) {
                Ok(inspected) => inspected,
                Err(_) => Err("storage stopped answering while the media folder was inspected; file was not marked deleted".into()),
            }
        }
    };
    (result, observed)
}

/// Read-only: the row's file is an ordinary file reached only through ordinary folders, or its
/// ordinary parent folder holds no such entry.
fn inspect_row_file(target: PathBuf, alias_root: Option<&Path>) -> Result<RowFile, String> {
    let parent = target.parent().ok_or("media path has no parent folder; nothing was deleted")?;
    for folder in parent.ancestors().filter(|folder| folder.parent().is_some()) {
        let metadata = fs::symlink_metadata(folder).map_err(|error| format!(
            "media folder cannot be inspected ({}): {error}; file was not marked deleted", folder.display()
        ))?;
        if !metadata.is_dir() || is_path_link(&metadata) {
            return Err(format!(
                "media folder is a link or is not a folder ({}); nothing was deleted", folder.display()
            ));
        }
    }
    match fs::symlink_metadata(&target) {
        Ok(metadata) if is_path_link(&metadata) => {
            Err("media path is a link or reparse point, not the file itself; nothing was deleted".into())
        }
        Ok(metadata) if metadata.is_file() => Ok(RowFile::Present(target, metadata.len())),
        Ok(_) => Err("media path is not a regular file; nothing was deleted".into()),
        // Absent only when the share (and the alias target) answers; a share or host that is not
        // there says "not found" too, and must never settle a deletion.
        Err(error) if crate::media_probe::absence_confirmed(&target, &error, alias_root) => Ok(RowFile::Absent(target)),
        Err(error) => Err(format!("storage is unreachable; file was not marked deleted: {error}")),
    }
}

/// A delete that was confirmed as permanent for this record because it is on network storage.
const NETWORK_PERMANENT: &str = "network_permanent";

/// The outcome of a delete on network storage that nobody confirmed for this record.
const NETWORK_NOT_CONFIRMED: &str = "network_delete_not_confirmed";
const NO_RECYCLE_BIN_MESSAGE: &str = "This file is on network storage, which has no Recycle Bin. Nothing was deleted. \
    It can only be deleted there for good, and that has to be confirmed.";
/// The outcome for a file whose location is not known now.
const LOCATION_UNKNOWN: &str = "storage_location_unknown";
const LOCATION_UNKNOWN_MESSAGE: &str = "It is not known now where this file is: its drive is not connected. Nothing was deleted.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageKind {
    Local,
    /// Windows keeps no Recycle Bin on network shares: a shell delete there can remove the file
    /// for good.
    Network,
    /// For example a mapped drive that is not connected; never treated as local.
    Unknown,
}

pub(crate) fn on_network_storage(path: &Path) -> bool {
    storage_kind(path) == StorageKind::Network
}

/// Where a file is. The path is the one after alias resolution, so an alias to a share counts as
/// the share. Storage is not touched.
fn storage_kind(path: &Path) -> StorageKind {
    #[cfg(test)]
    if let Some(kind) = STORAGE_FOR_TEST.lock().unwrap().iter().find(|(root, _)| path.starts_with(root)).map(|(_, kind)| *kind) {
        return kind;
    }
    kind_of_path(path, drive_kind)
}

/// Folders a test declares to be on network storage or of unknown location.
#[cfg(test)]
static STORAGE_FOR_TEST: Mutex<Vec<(PathBuf, StorageKind)>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn storage_for_test(root: &Path, kind: StorageKind) {
    let mut known = STORAGE_FOR_TEST.lock().unwrap();
    known.retain(|(known, _)| known != root);
    known.push((root.to_path_buf(), kind));
}

fn kind_of_path(path: &Path, drive_kind: impl Fn(u8) -> StorageKind) -> StorageKind {
    let text = path.to_string_lossy().replace('/', "\\");
    let text = text.as_str();
    let drive = |rest: &str| {
        let bytes = rest.as_bytes();
        (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':').then(|| bytes[0].to_ascii_uppercase())
    };
    if let Some(rest) = text.strip_prefix("\\\\?\\").or_else(|| text.strip_prefix("\\\\.\\")) {
        let share = rest.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("UNC\\"));
        return if share { StorageKind::Network } else { drive(rest).map_or(StorageKind::Unknown, drive_kind) };
    }
    if text.starts_with("\\\\") {
        return StorageKind::Network;
    }
    drive(text).map_or(StorageKind::Unknown, drive_kind)
}

#[cfg(windows)]
fn drive_kind(letter: u8) -> StorageKind {
    let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
    drive_type_kind(unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) })
}

#[cfg(not(windows))]
fn drive_kind(_letter: u8) -> StorageKind {
    StorageKind::Local
}

/// `GetDriveTypeW`: a drive without a root, such as a mapped drive that is not connected, and a
/// drive of unknown type are not local.
fn drive_type_kind(drive_type: u32) -> StorageKind {
    match drive_type {
        4 => StorageKind::Network,
        2 | 3 | 5 | 6 => StorageKind::Local,
        _ => StorageKind::Unknown,
    }
}

/// Every Recycle Bin delete of the product goes through here; only a local file is handed on.
fn move_to_recycle_bin(target: &Path) -> Result<(), String> {
    match storage_kind(target) {
        StorageKind::Local => recycle(target),
        StorageKind::Network => Err(NO_RECYCLE_BIN_MESSAGE.into()),
        StorageKind::Unknown => Err(LOCATION_UNKNOWN_MESSAGE.into()),
    }
}

#[cfg(not(test))]
fn recycle(target: &Path) -> Result<(), String> {
    trash::delete(target).map_err(|error| error.to_string())
}

/// Tests keep out of the operator's Recycle Bin.
#[cfg(test)]
fn recycle(target: &Path) -> Result<(), String> {
    let mut name = target.as_os_str().to_owned();
    name.push(".recycled");
    fs::rename(target, name).map_err(|error| error.to_string())
}

#[cfg(test)]
mod network_storage_tests {
    use super::*;

    #[test]
    fn k10_network_paths_are_recognized_in_every_spelling() {
        let drives = |letter: u8| match letter {
            b'Z' => drive_type_kind(4),
            // A mapped drive that is not connected has no root directory.
            b'Y' => drive_type_kind(1),
            b'X' => drive_type_kind(0),
            _ => drive_type_kind(3),
        };
        for path in [
            r"\\nas\video\clip.mkv", r"\\?\UNC\nas\video\clip.mkv", r"\\?\unc\nas\video\clip.mkv", "//nas/video/clip.mkv",
            r"\\.\UNC\nas\video\clip.mkv", r"Z:\video\clip.mkv", r"z:/video/clip.mkv", r"\\?\Z:\video\clip.mkv",
        ] {
            assert_eq!(kind_of_path(Path::new(path), drives), StorageKind::Network, "{path}");
        }
        for path in [r"C:\video\clip.mkv", r"\\?\C:\video\clip.mkv", r"D:/video/clip.mkv"] {
            assert_eq!(kind_of_path(Path::new(path), drives), StorageKind::Local, "{path}");
        }
        for path in [r"Y:\video\clip.mkv", r"\\?\Y:\video\clip.mkv", r"X:\clip.mkv", r"\\?\Volume{0000}\clip.mkv", r"relative\clip.mkv", ""] {
            assert_eq!(kind_of_path(Path::new(path), drives), StorageKind::Unknown, "{path}");
        }
        // No drive of this machine has this letter: it is unknown, and the Recycle Bin gets nothing.
        if let Some(free) = (b'A'..=b'Z').rev().find(|letter| drive_kind(*letter) == StorageKind::Unknown) {
            let path = format!("{}:\\clip.mkv", char::from(free));
            assert_eq!(move_to_recycle_bin(Path::new(&path)), Err(LOCATION_UNKNOWN_MESSAGE.to_owned()));
        }
        // This machine's own temporary folder is local.
        assert!(!on_network_storage(&std::env::temp_dir()));
    }

    #[test]
    fn k10_a_recycle_bin_delete_of_a_network_path_does_no_file_operation() {
        // The name resolves nowhere; the refusal comes before any file operation could try it.
        let started = std::time::Instant::now();
        for path in [r"\\voxvulgi-no-such-host.invalid\share\clip.mkv", r"\\?\UNC\voxvulgi-no-such-host.invalid\share\clip.mkv"] {
            assert_eq!(move_to_recycle_bin(Path::new(path)), Err(NO_RECYCLE_BIN_MESSAGE.to_owned()));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn k10_every_recycle_bin_delete_goes_through_the_check() {
        let source = include_str!("files.rs").replace("\r\n", "\n");
        let (before, tests) = source.split_once("mod network_storage_tests {").unwrap();
        let code = format!("{before}{}", tests.split_once(&format!("/// Removes {}", "the row")).unwrap().1);
        assert_eq!(code.matches("trash::delete(").count(), 1, "only move_to_recycle_bin calls the Recycle Bin");
        assert_eq!(code.matches("move_to_recycle_bin(&path)?").count(), 1);
        assert!(code.matches("match storage_kind(").count() >= 2, "decided before the deletion is reserved and again at the delete");
    }
}

/// Removes the row's file only while it is still the location verified before the reservation.
/// Never removes a folder: both calls below receive a path just verified as an ordinary file.
fn delete_installed_row_file(
    paths: &AppPaths, row_media_path: &str, planned: &Path, mode: &str,
    path_key: &str, expected: Option<&identity::FileIdentity>,
) -> Result<(PathBuf, bool), String> {
    match installed_row_file(paths, row_media_path)? {
        RowFile::Present(target, _) | RowFile::Absent(target) if target != planned => {
            Err("media location changed while the deletion was prepared; nothing was deleted".into())
        }
        RowFile::Absent(target) if expected.is_none() => Ok((target, false)),
        RowFile::Absent(_) => Err("The confirmed file is no longer at this path. Review the deletion again.".into()),
        RowFile::Present(target, _) => {
            delete_verified_file(&target, mode, path_key, expected)?;
            Ok((target, true))
        }
    }
}

fn anchored_file_path(target: &Path, expected_key: &str) -> Result<PathBuf, String> {
    // Open a mapped file at its share address so a drive remap cannot redirect the operation.
    let plain = plain_windows_path(&target.to_string_lossy());
    let target = mapped_spelling(&plain, mapped_drive).map(PathBuf::from).unwrap_or_else(|| target.to_owned());
    if file_key(&[], &target.to_string_lossy()) != expected_key {
        return Err("The storage location changed. Review the deletion again.".into());
    }
    Ok(target)
}

fn delete_verified_file(
    target: &Path, mode: &str, path_key: &str, expected: Option<&identity::FileIdentity>,
) -> Result<(), String> {
    let expected = expected.ok_or("A file appeared at this path after the preview. Review the deletion again.")?;
    let expected_storage = match mode {
        NETWORK_PERMANENT => StorageKind::Network,
        "trash" | "permanent" => StorageKind::Local,
        value => return Err(format!("unsupported file deletion mode: {value}")),
    };
    let path = anchored_file_path(target, path_key)?;
    if storage_kind(&path) != expected_storage {
        return Err("media location changed while the deletion was prepared; nothing was deleted".into());
    }
    let file = identity::open(&path, mode != "trash")?;
    if &identity::identify(&file)? != expected {
        return Err("The file at this path changed. Review the deletion again.".into());
    }
    if mode == "trash" {
        // The Recycle Bin uses an OS path operation. Keep the verified file open while handing it off.
        move_to_recycle_bin(&path)?;
    } else {
        identity::permanently_remove(file, &path)?;
    }
    Ok(())
}

/// Installed profile: folder of the row's deleted file, resolved like the SQLite desktop's
/// `library::operator_deleted_redownload_target`. The replacement is written there.
fn installed_replacement_folder(paths: &AppPaths, row_media_path: &str) -> Result<PathBuf, String> {
    let resolved = installed_row_location(paths, row_media_path)?;
    resolved.parent().map(Path::to_path_buf).ok_or_else(|| "deleted video path has no parent folder".into())
}

fn is_path_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Deletions that a stop of the application cut off, looked at in one step.
const PENDING_DELETES_PER_STEP: usize = 25;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PendingDeletes {
    /// The file was gone: the deletion is recorded.
    pub recorded: usize,
    /// The file is still there: nothing was deleted and the record is available again.
    pub released: usize,
    /// Storage did not answer: looked at again later.
    pub waiting: usize,
}

impl SurrealTrial {
    /// Settles deletions that were reserved but not recorded, after a crash between the two. Until
    /// then the record is neither available nor deleted and nothing downloads its media. No file
    /// is deleted here.
    pub(crate) fn reconcile_pending_deletes(&self, paths: &AppPaths, cursor: &mut String) -> Result<PendingDeletes, String> {
        let rows = self.query(
            "SELECT <string>vv_id AS key, vv_id, media_path, source_uri, native_delete_nonce ?? NULL AS nonce, file_delete_method AS mode
                FROM library_item WITH INDEX idx_vv_library_status_created
                WHERE file_status = 'delete_pending' AND (native_delete_follower_of ?? NULL) = NULL
                    AND <string>vv_id > string::slice($cursor, 1) ORDER BY key LIMIT $limit;",
            json!({"cursor": format!("~{cursor}"), "limit": PENDING_DELETES_PER_STEP}),
        )?;
        let rows = rows.first().and_then(Value::as_array).cloned().unwrap_or_default();
        // Storage that stays away must not keep the records behind it from being settled.
        *cursor = if rows.len() < PENDING_DELETES_PER_STEP { String::new() } else {
            rows.last().and_then(|row| row["key"].as_str()).unwrap_or_default().to_owned()
        };
        let mut settled = PendingDeletes::default();
        for row in &rows {
            let (Some(item_id), Some(path)) = (row["vv_id"].as_str(), row["media_path"].as_str()) else { continue };
            // A deletion that runs now settles itself.
            let Ok(_active) = InFlight::acquire(paths, item_id) else { continue };
            let found = if self_contained_profile(paths) {
                owned_media_target(&paths.base_dir, Path::new(path)).map(|(_, exists)| exists)
            } else {
                installed_row_file(paths, path).map(|file| matches!(file, RowFile::Present(..)))
            };
            // A deletion the SQLite application left half done has no reservation of its own yet.
            let adopted;
            let nonce = match row["nonce"].as_str() {
                Some(nonce) => nonce,
                None if found.is_err() => { settled.waiting += 1; continue }
                None => {
                    let source = row["source_uri"].as_str().and_then(canonical_media_source).map(|source| json!({
                        "service": source.service, "media": format!("~{}", source.media_id), "url": format!("~{}", source.canonical_url),
                    }));
                    adopted = Uuid::new_v4().to_string();
                    let _writer = self.lock_trial_work()?;
                    self.query(ADOPT, json!({"item_id": item_id, "nonce": adopted, "source": source, "now": now_ms()}))?;
                    adopted.as_str()
                }
            };
            match found {
                Err(_) => settled.waiting += 1,
                Ok(true) => {
                    let _writer = self.lock_trial_work()?;
                    self.query(REOPEN, json!({"item_id": item_id, "nonce": nonce, "now": now_ms()}))?;
                    settled.released += 1;
                }
                Ok(false) => {
                    let same_paths = self.spellings_of_file(paths, path)?;
                    let _writer = self.lock_trial_work()?;
                    self.query(FINALIZE, json!({
                        "item_id": item_id, "nonce": nonce, "literal_paths": [format!("~{path}")],
                        "mode": row["mode"].as_str().unwrap_or("permanent"), "now": now_ms(), "same_paths": same_paths,
                    }))?;
                    settled.recorded += 1;
                }
            }
        }
        Ok(settled)
    }

    /// Reserves a deletion as `desktop_delete_library_files` does, then stops, as a crash would.
    #[cfg(test)]
    pub(crate) fn reserve_delete_for_crash_test(&self, item_id: &str, media_path: &str, source_uri: &str) {
        let row = plan::FileRecord {
            id: item_id.into(), media_path: media_path.into(), source_uri: Some(source_uri.into()), thumbnail_path: None,
        };
        self.reserve_file_deletion(item_id, media_path, "permanent", &[row]).unwrap();
    }

    #[cfg(test)]
    pub(crate) fn reserve_shared_delete_for_crash_test(&self, paths: &AppPaths, item_id: &str) {
        let item = self.desktop_get_library_item(item_id).unwrap();
        let aliases = self.alias_records(paths);
        let key = file_key(&aliases, &item.media_path);
        let rows = self.same_file_records(&aliases, &item.media_path, &key).unwrap();
        self.reserve_file_deletion(item_id, &item.media_path, "permanent", &rows).unwrap();
    }

    fn reserve_file_deletion(
        &self, item_id: &str, stored: &str, mode: &str, rows: &[plan::FileRecord],
    ) -> Result<(String, bool), String> {
        let nonce = Uuid::new_v4().to_string();
        let sources: Vec<_> = rows.iter().filter_map(|row| row.source().map(|source| source_binding(&row.id, source))).collect();
        let same_paths = file_spellings(stored, rows);
        let expected_siblings: Vec<_> = rows.iter().filter(|row| row.id != item_id).map(|row| &row.id).collect();
        let _writer = self.lock_trial_work()?;
        let reserve: Value = decode_projection(self.query(RESERVE, json!({
            "item_id": item_id, "stored_path": format!("~{stored}"), "nonce": nonce,
            "sources": sources, "mode": mode, "now": now_ms(), "same_paths": same_paths,
            "expected_siblings": expected_siblings,
        })).map_err(|error| format!("Could not reserve media deletion. The item may be in use or changed: {error}"))?, "reserved")?;
        let was_pending = reserve["was_pending"].as_bool().ok_or("Invalid media deletion reservation")?;
        Ok((nonce, was_pending))
    }

    fn alias_records(&self, paths: &AppPaths) -> Vec<RootAliasRecord> {
        if self_contained_profile(paths) { return Vec::new(); }
        load_root_aliases(paths).map(|config| config.aliases).unwrap_or_default()
    }

    /// Every stored spelling of the file `stored` names, in lower case and marked as text.
    fn spellings_of_file(&self, paths: &AppPaths, stored: &str) -> Result<Vec<String>, String> {
        let aliases = self.alias_records(paths);
        let key = file_key(&aliases, stored);
        let rows = self.same_file_records(&aliases, stored, &key)?;
        Ok(file_spellings(stored, &rows))
    }

    fn same_file_records(
        &self, aliases: &[RootAliasRecord], stored: &str, key: &str,
    ) -> Result<Vec<plan::FileRecord>, String> {
        Ok(self.records_of_files(&[stored])?.into_iter()
            .filter(|row| file_key(aliases, &row.media_path) == key).collect())
    }

    /// Deletes the files of the selected records. A file on network storage is deleted there for
    /// good, and only for a record `network_confirmed` names; one whose location is not known is
    /// not deleted.
    pub fn desktop_delete_library_files(
        &self, paths: &AppPaths, item_ids: &[String], mode: &str, network_confirmed: &[String],
    ) -> Result<LibraryFileDeleteReceipt, String> {
        self.desktop_delete_library_files_with_plan(paths, item_ids, mode, network_confirmed, None)
    }

    pub fn desktop_delete_library_files_with_plan(
        &self, paths: &AppPaths, item_ids: &[String], mode: &str, network_confirmed: &[String],
        confirmed_files: Option<&[LibraryFileDeletePlanFile]>,
    ) -> Result<LibraryFileDeleteReceipt, String> {
        let mode = match mode.trim() {
            "trash" => "trash",
            "permanent" => "permanent",
            value => return Err(format!("unsupported file deletion mode: {value}")),
        };
        let mut seen = HashSet::new();
        let ids: Vec<_> = item_ids.iter().map(|id| id.trim()).filter(|id| !id.is_empty() && seen.insert(*id)).take(501).collect();
        if ids.is_empty() { return Err("select at least one library item".into()); }
        if ids.len() > 500 { return Err("too many selected library items (max 500)".into()); }
        let mut receipt = LibraryFileDeleteReceipt {
            mode: mode.into(), requested: ids.len(), deleted: 0, already_deleted: 0, failed: 0,
            results: Vec::with_capacity(ids.len()),
        };
        for id in ids {
            let result = self.delete_rehearsal_file(
                paths, id, mode, network_confirmed.iter().any(|confirmed| confirmed.trim() == id), confirmed_files,
            );
            match result.outcome.as_str() {
                "deleted" => receipt.deleted += 1,
                "already_deleted" => receipt.already_deleted += 1,
                _ => receipt.failed += 1,
            }
            receipt.results.push(result);
        }
        Ok(receipt)
    }

    fn delete_rehearsal_file(
        &self, paths: &AppPaths, item_id: &str, requested_mode: &str, network_confirmed: bool,
        confirmed_files: Option<&[LibraryFileDeletePlanFile]>,
    ) -> LibraryFileDeleteResult {
        let mut result = LibraryFileDeleteResult {
            item_id: item_id.to_string(), title: None, media_path: None, outcome: "failed".into(), message: String::new(),
        };
        let deleted = (|| -> Result<(&str, String), String> {
            let _active = InFlight::acquire(paths, item_id)?;
            let item = self.desktop_get_library_item(item_id)?;
            result.title = Some(item.title);
            result.media_path = Some(item.media_path.clone());
            if item.file_status == "operator_deleted" {
                return Ok(("already_deleted", "media file is already marked deleted".into()));
            }
            if !matches!(item.file_status.as_str(), "available" | "delete_pending") {
                return Err(format!("unsupported current file status: {}", item.file_status));
            }
            let stored = Path::new(&item.media_path);
            let mut mode = requested_mode;
            let aliases = self.alias_records(paths);
            let key = file_key(&aliases, &item.media_path);
            let _file_operation = InFlight::acquire(paths, &format!("file:{key}"))?;
            // Installed profile: the row's own alias-resolved file, as the SQLite desktop deletes it.
            // Any copy: only this profile's worker output.
            let isolated = self_contained_profile(paths);
            let (target, present) = if !isolated {
                // Decided before storage is asked for anything.
                match storage_kind(&installed_row_location(paths, &item.media_path)?) {
                    StorageKind::Unknown => return Ok((LOCATION_UNKNOWN, LOCATION_UNKNOWN_MESSAGE.into())),
                    StorageKind::Network if !network_confirmed => return Ok((NETWORK_NOT_CONFIRMED, NO_RECYCLE_BIN_MESSAGE.into())),
                    StorageKind::Network => mode = NETWORK_PERMANENT,
                    StorageKind::Local => {}
                }
                let (row_file, observed) = installed_row_file_observed(paths, &item.media_path);
                if let Some(observed) = observed {
                    self.commit_media_observations(&[observed]);
                }
                match row_file? {
                    RowFile::Present(target, _) => (target, true),
                    RowFile::Absent(target) => (target, false),
                }
            } else {
                let (target, exists) = owned_media_target(&paths.base_dir, stored)?;
                match storage_kind(&target) {
                    StorageKind::Unknown => return Ok((LOCATION_UNKNOWN, LOCATION_UNKNOWN_MESSAGE.into())),
                    StorageKind::Network if !network_confirmed => return Ok((NETWORK_NOT_CONFIRMED, NO_RECYCLE_BIN_MESSAGE.into())),
                    StorageKind::Network => mode = NETWORK_PERMANENT,
                    StorageKind::Local => {}
                }
                (target, exists)
            };
            let current_key = file_key(&[], &target.to_string_lossy());
            let observed = if present {
                let target = anchored_file_path(&target, &current_key)?;
                Some(bounded_storage_inspection(move || identity::probe(&target))
                    .map_err(|_| "Storage stopped answering while the file identity was checked.")??)
            } else {
                None
            };
            let stored_mode = if mode == NETWORK_PERMANENT { "permanent" } else { mode };
            let mut rows = self.same_file_records(&aliases, &item.media_path, &key)?;
            rows.sort_by(|left, right| (left.id != item_id, &left.id).cmp(&(right.id != item_id, &right.id)));
            if let Some(confirmed_files) = confirmed_files {
                let confirmed_file = confirmed_files.iter()
                    .find(|file| file.selected_item_ids.iter().any(|selected| selected == item_id))
                    .ok_or("The file was not in the confirmed deletion preview")?;
                let expected_storage = if mode == NETWORK_PERMANENT { LibraryFileDeleteStorage::Network } else { LibraryFileDeleteStorage::Local };
                let mut actual_ids: Vec<_> = rows.iter().map(|row| row.id.clone()).collect();
                actual_ids.sort();
                if current_key != confirmed_file.path_key || confirmed_file.storage != expected_storage
                    || confirmed_file.bytes != observed.as_ref().map(|file| file.bytes)
                    || confirmed_file.file_identity.as_deref() != observed.as_ref().map(|file| file.stamp.as_str())
                    || actual_ids != confirmed_file.affected_item_ids
                {
                    return Err("The file or its shared records changed. Review the deletion again.".into());
                }
                self.verify_delete_plan_links(confirmed_file, &rows, &aliases)?;
            }
            let posters: Vec<_> = rows.iter().map(|row| (row.id.as_str(), row.thumbnail_path.as_deref())).collect();
            preserve_archive_posters(paths, &posters, !isolated)?;
            let (nonce, was_pending) = self.reserve_file_deletion(item_id, &item.media_path, stored_mode, &rows)?;
            let filesystem = if !isolated {
                delete_installed_row_file(paths, &item.media_path, &target, mode, &current_key, observed.as_ref())
            } else {
                owned_media_target(&paths.base_dir, stored).and_then(|(current, exists)| {
                    if current != target {
                        return Err("media location changed while the deletion was prepared; nothing was deleted".into());
                    }
                    if exists {
                        delete_verified_file(&target, mode, &current_key, observed.as_ref())?;
                    } else if observed.is_some() {
                        return Err("The confirmed file is no longer at this path. Review the deletion again.".into());
                    }
                    Ok((target, exists))
                })
            };
            let (physical, existed) = match filesystem {
                Ok(result) => result,
                Err(error) => {
                    if !was_pending {
                        let _writer = self.lock_trial_work()?;
                        self.query(REOPEN, json!({"item_id": item_id, "nonce": nonce, "now": now_ms()}))
                            .map_err(|rollback| format!("{error}; deletion reservation could not be released: {rollback}"))?;
                    }
                    return Err(error);
                }
            };
            let physical = physical.to_string_lossy();
            let mut literal_paths = vec![format!("~{}", item.media_path)];
            if !physical.eq_ignore_ascii_case(&item.media_path) { literal_paths.push(format!("~{physical}")); }
            let finalized: Value = {
                let _writer = self.lock_trial_work()?;
                decode_projection(self.query(FINALIZE, json!({
                    "item_id": item_id, "nonce": nonce, "literal_paths": literal_paths, "mode": stored_mode, "now": now_ms(),
                    "same_paths": file_spellings(&item.media_path, &rows),
                })).map_err(|error| format!("The file is absent, but deletion finalization failed: {error}"))?, "deleted")?
            };
            if finalized["deleted"] != true { return Err("The file is absent, but the deletion receipt is missing".into()); }
            let message = if !existed { "file was already absent; canonical item is now marked deleted" }
                else if mode == "trash" { "file moved to the OS Recycle Bin and marked deleted" }
                else if requested_mode == "trash" { "file permanently removed from network storage and marked deleted" }
                else { "file permanently removed and marked deleted" };
            Ok(("deleted", message.into()))
        })();
        match deleted {
            Ok((outcome, message)) => { result.outcome = outcome.into(); result.message = message; }
            Err(error) => result.message = error,
        }
        result
    }

    pub fn desktop_manual_deleted_redownload(
        &self, paths: &AppPaths, item_ids: &[String], subscription_id: Option<&str>,
    ) -> Result<ManualDeletedRedownloadReceipt, String> {
        let mut seen = HashSet::new();
        let ids: Vec<_> = item_ids.iter().map(|id| id.trim())
            .filter(|id| !id.is_empty() && seen.insert(*id)).take(501).collect();
        if ids.is_empty() { return Err("select at least one deleted video".into()); }
        if ids.len() > 500 { return Err("too many selected deleted videos (max 500)".into()); }
        let subscription_id = subscription_id.map(str::trim).filter(|value| !value.is_empty());
        let batch_id = Uuid::new_v4().to_string();
        let mut receipt = ManualDeletedRedownloadReceipt {
            requested: ids.len(), queued: 0, failed: 0, batch_id, results: Vec::with_capacity(ids.len()),
        };
        for item_id in ids {
            let mut result = ManualDeletedRedownloadResult {
                item_id: item_id.into(), title: None, job_id: None, outcome: "failed".into(), message: String::new(),
            };
            match self.enqueue_deleted_replacement(paths, item_id, subscription_id, &receipt.batch_id, &mut result.title) {
                Ok(job_id) => {
                    receipt.queued += 1;
                    result.job_id = Some(job_id);
                    result.outcome = "queued".into();
                    result.message = "explicit replacement queued; deleted state remains until import succeeds".into();
                }
                Err(error) => { receipt.failed += 1; result.message = error; }
            }
            receipt.results.push(result);
        }
        Ok(receipt)
    }

    pub(crate) fn enqueue_deleted_replacement(
        &self, paths: &AppPaths, item_id: &str, subscription_id: Option<&str>, batch_id: &str, title: &mut Option<String>,
    ) -> Result<String, String> {
        let _active = InFlight::acquire(paths, item_id)?;
        let lookup = format!(r#"
            BEGIN READ ONLY;
            {REDOWNLOAD_SCOPE}
            RETURN {{ item: $item, identity: $identity, previous: $previous, excluded: array::len($excluded) > 0 }};
            COMMIT;
        "#);
        let context: RedownloadContext = decode_projection(self.query(&lookup, json!({"item_id": item_id}))?, "excluded")?;
        let item = match context.item {
            Some(item) if item.file_status == "operator_deleted" => item,
            Some(item) if item.file_status == "delete_pending" => {
                return Err("Wait for the file deletion to settle before restoring this video.".into());
            }
            _ => return Err("selected item is not an operator-deleted canonical YouTube video".into()),
        };
        let file_key = file_key(&self.alias_records(paths), &item.media_path);
        let _file_operation = InFlight::acquire(paths, &format!("file:{file_key}"))?;
        let identity = context.identity.ok_or("selected item is not an operator-deleted canonical YouTube video")?;
        *title = Some(item.title.clone());
        if context.excluded { return Err("video excluded; use Restore and redownload from its playlist".into()); }
        let source = canonical_media_source(&identity.canonical_url)
            .filter(|source| source.service == "youtube" && source.media_id == identity.media_id)
            .ok_or("selected item has an invalid canonical YouTube source")?;
        let installed = !self_contained_profile(paths);
        let output_dir = if installed {
            installed_replacement_folder(paths, &item.media_path)?
        } else {
            let (physical, _) = owned_media_target(&paths.base_dir, Path::new(&item.media_path))?;
            physical.parent().ok_or("deleted video path has no parent folder")?.to_path_buf()
        };
        // The installed worker writes into a saved folder only for a destination-bound ticket, and
        // accepts that binding on the single track (a recurring ticket needs a refresh parent).
        let track = if subscription_id.is_some() && !installed { "youtube_recurring" } else { "youtube_single" };
        let params = json!({
            "url": source.canonical_url, "canonical_source_url": source.canonical_url,
            "subscription_id": subscription_id, "provider": "youtube_yt_dlp_v1", "title": item.title,
            "output_dir": output_dir, "operator_deleted_replacement_item_id": item_id,
        }).to_string();
        let now = now_ms();
        let (job_id, attempt, new_job, change) = replacement_job(
            &context.previous, &params, batch_id, track, Some(&item.title), Some(item_id), now,
        )?;
        // Bind the installed ticket to these exact parameters so the worker honours `output_dir`.
        let (ticket, destination) = if installed {
            let digest = u32::try_from(attempt).ok()
                .and_then(|attempt| copied_destination_binding(&params, attempt).ok().flatten())
                .ok_or("deleted video folder is not a usable saved destination")?;
            (INSTALLED_REPLACEMENT_TICKET, Some(format!("~{digest}")))
        } else {
            ("", None)
        };
        let sql = crate::surreal_store_text::with_text(&format!("BEGIN TRANSACTION;\n{REDOWNLOAD_SCOPE}\n{REDOWNLOAD_CHECKS}\n{ADMIT_REPLACEMENT_JOB}\n{ticket}\n{REDOWNLOAD_LINKAGE}\nCOMMIT;"));
        let _writer = self.lock_trial_work()?;
        let result: Value = decode_projection(self.query(&sql, json!({
            "item_id": item_id, "job_id": job_id, "attempt": attempt, "now": now,
            "new_job": new_job, "change": change, "history_limit": crate::jobs::JOB_ATTEMPT_HISTORY_LIMIT,
            "literal_media_path": format!("~{}", item.media_path), "literal_source_url": format!("~{}", identity.canonical_url),
            "literal_destination_sha256": destination,
        }))?, "queued")?;
        if result["queued"] != true { return Err("canonical replacement was not queued".into()); }
        Ok(job_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::RuntimeMode;
    use crate::root_rebind::{RootAliasRecord, RootAliasesConfig, ALIAS_TARGET_CACHE_TTL};

    fn write(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"media").unwrap();
    }

    fn delete_installed_for_test(paths: &AppPaths, stored: &str, target: &Path, mode: &str) -> Result<(PathBuf, bool), String> {
        let expected = identity::probe(target).ok();
        let key = file_key(&[], &target.to_string_lossy());
        delete_installed_row_file(paths, stored, target, mode, &key, expected.as_ref())
    }

    #[test]
    fn wp0396_final_delete_refuses_same_size_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("previewed.mkv");
        write(&target);
        let expected = identity::probe(&target).unwrap();
        let retired = temp.path().join("retired.mkv");
        fs::rename(&target, &retired).unwrap();
        fs::write(&target, b"other").unwrap();
        let key = file_key(&[], &target.to_string_lossy());
        assert!(delete_verified_file(&target, "permanent", &key, Some(&expected)).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"other");
        assert_eq!(fs::read(&retired).unwrap(), b"media");
    }

    #[test]
    fn k14_4_spellings_of_one_file_have_one_key() {
        drive_for_test(b'Z', r"\\MIR\home");
        let key = file_key(&[], r"\\MIR\home\Video\A.mkv");
        for spelling in [r"Z:\Video\a.mkv", r"z:/video/A.MKV", r"\\?\UNC\mir\HOME\video\a.mkv", r"\\?\Z:\Video\a.mkv", r"\\mir\home\video\a.mkv"] {
            assert_eq!(file_key(&[], spelling), key, "{spelling}");
        }
        for other in [r"Y:\Video\a.mkv", r"\\MIR\other\Video\a.mkv", r"Z:\Video\b.mkv"] {
            assert_ne!(file_key(&[], other), key, "{other}");
        }
        let alias = RootAliasRecord { id: "a".into(), from_root: r"X:\old".into(), to_root: r"\\MIR\home".into(),
            verified_at_ms: 1, status: "active".into(), receipt_path: String::new() };
        assert_eq!(file_key(&[alias], r"X:\old\Video\a.mkv"), key);
    }

    #[test]
    fn wp0396_mapped_historical_share_resolves_its_verified_alias() {
        let aliases = [RootAliasRecord {
            id: "archive_test".into(), from_root: r"\\old-host\archive\old".into(), to_root: r"D:\video_archive".into(),
            verified_at_ms: 1, status: "active".into(), receipt_path: String::new(),
        }];
        let mapping = |letter| (letter == b'Q').then(|| r"\\old-host\archive".to_owned());
        let mapped = file_key_with_mapping(&aliases, r"Q:\old\clip.mkv", mapping);
        assert_eq!(mapped, file_key_with_mapping(&aliases, r"D:\video_archive\clip.mkv", mapping));
        let old_drive_path = r"Q:\old\clip.mkv";
        assert_eq!(delete_alias_resolution(&aliases, old_drive_path, mapped_spelling(old_drive_path, mapping).as_deref()).unwrap(),
            Some((r"\\old-host\archive\old\clip.mkv".into(), r"D:\video_archive\clip.mkv".into())));
    }

    fn text(path: &Path) -> &str {
        path.to_str().unwrap()
    }

    /// A profile whose runtime lives outside it, as the installed desktop has, and a library
    /// folder outside both.
    fn installed(root: &Path) -> (AppPaths, PathBuf) {
        let profile = root.join("profile");
        fs::create_dir_all(profile.join("config")).unwrap();
        let paths = AppPaths::installed(profile, root.join("local").join("runtime"), "0.0.0").unwrap();
        assert_ne!(paths.runtime_mode(), RuntimeMode::Isolated);
        assert!(!self_contained_profile(&paths));
        (paths, root.join("library"))
    }

    #[test]
    fn isolated_profile_still_refuses_media_outside_worker_media() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let profile = root.join("profile");
        let inside = profile.join("worker_media").join("job").join("video.mkv");
        let outside = root.join("library").join("video.mkv");
        write(&inside);
        write(&outside);
        let paths = AppPaths::new(profile);
        assert!(self_contained_profile(&paths));
        assert_eq!(owned_media_target(&paths.base_dir, &inside).unwrap(), (inside, true));
        assert_eq!(
            owned_media_target(&paths.base_dir, &outside).unwrap_err(),
            "Only media created in this rehearsal's worker output can be deleted."
        );
        assert!(outside.is_file());
    }

    #[test]
    fn installed_profile_proof_copy_keeps_the_copy_rules() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().canonicalize().unwrap().join("profile");
        fs::create_dir_all(&profile).unwrap();
        let runtime = profile.join("installed_local_app_data").join("runtime");
        let proof = AppPaths::installed(profile, runtime, "0.0.0").unwrap();
        assert_ne!(proof.runtime_mode(), RuntimeMode::Isolated);
        assert!(self_contained_profile(&proof));
    }

    #[test]
    fn installed_profile_accepts_only_the_rows_regular_file() {
        let temp = tempfile::tempdir().unwrap();
        let (paths, library) = installed(&temp.path().canonicalize().unwrap());
        let folder = library.join("channel");
        let media = folder.join("video.mkv");
        write(&media);
        assert!(matches!(installed_row_file(&paths, text(&media)).unwrap(), RowFile::Present(found, _) if found == media));

        // A folder is never a target.
        assert!(installed_row_file(&paths, text(&folder)).unwrap_err().contains("not a regular file"));
        assert!(delete_installed_for_test(&paths, text(&folder), &folder, "permanent").is_err());

        // A missing file is never a delete target: nothing is removed, and it only counts as
        // absent while its own folder answers.
        let missing = folder.join("gone.mkv");
        assert_eq!(installed_row_file(&paths, text(&missing)).unwrap(), RowFile::Absent(missing.clone()));
        assert_eq!(
            delete_installed_for_test(&paths, text(&missing), &missing, "permanent").unwrap(),
            (missing, false)
        );
        assert!(installed_row_file(&paths, text(&library.join("no_folder").join("gone.mkv"))).is_err());

        // Not one absolute file path.
        assert!(installed_row_file(&paths, "channel\\video.mkv").is_err());
        assert!(installed_row_file(&paths, &format!("{}\\..\\channel\\video.mkv", text(&folder))).is_err());
        assert!(installed_row_file(&paths, &format!(" {}", text(&media))).is_err());

        assert!(folder.is_dir());
        assert!(media.is_file());
    }

    #[test]
    fn installed_delete_refuses_a_path_that_differs_from_the_rows() {
        let temp = tempfile::tempdir().unwrap();
        let (paths, library) = installed(&temp.path().canonicalize().unwrap());
        let row = library.join("channel").join("video.mkv");
        let other = library.join("channel").join("other.mkv");
        write(&row);
        write(&other);

        let refused = delete_installed_for_test(&paths, text(&row), &other, "permanent").unwrap_err();
        assert!(refused.contains("media location changed"), "{refused}");
        assert!(row.is_file() && other.is_file());
        assert!(delete_installed_for_test(&paths, text(&row), &row, "shred").is_err());
        assert!(row.is_file());

        assert_eq!(
            delete_installed_for_test(&paths, text(&row), &row, "permanent").unwrap(),
            (row.clone(), true)
        );
        assert!(!row.exists());
        assert!(other.is_file());
        assert!(library.join("channel").is_dir());
    }

    #[test]
    fn installed_delete_uses_the_active_alias_target_or_refuses() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (paths, _) = installed(&root);
        let (old_root, new_root) = (root.join("old_root"), root.join("new_root"));
        let stored = old_root.join("channel").join("video.mkv");
        let current = new_root.join("channel").join("video.mkv");
        write(&stored);
        write(&current);
        let aliases = RootAliasesConfig {
            schema_version: 1,
            aliases: vec![RootAliasRecord {
                id: "alias-1".into(), from_root: text(&old_root).into(), to_root: text(&new_root).into(),
                verified_at_ms: 1, status: "active".into(), receipt_path: String::new(),
            }],
        };
        fs::write(paths.root_aliases_config_path(), serde_json::to_vec(&aliases).unwrap()).unwrap();

        assert!(matches!(installed_row_file(&paths, text(&stored)).unwrap(), RowFile::Present(found, _) if found == current));
        assert_eq!(installed_replacement_folder(&paths, text(&stored)).unwrap(), new_root.join("channel"));
        assert_eq!(
            delete_installed_for_test(&paths, text(&stored), &current, "permanent").unwrap(),
            (current.clone(), true)
        );
        assert!(!current.exists());
        assert!(stored.is_file());

        // With the alias target gone the SQLite desktop falls back to the stored path. That file
        // is not provably the row's file, so it must survive.
        fs::remove_dir_all(&new_root).unwrap();
        std::thread::sleep(ALIAS_TARGET_CACHE_TTL + std::time::Duration::from_millis(300));
        let refused = installed_row_file(&paths, text(&stored)).unwrap_err();
        assert!(refused.contains("alias"), "{refused}");
        assert!(delete_installed_for_test(&paths, text(&stored), &stored, "permanent").is_err());
        assert!(stored.is_file());
    }

    #[cfg(windows)]
    #[test]
    fn installed_profile_refuses_linked_folders_and_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (paths, library) = installed(&root);
        let real = root.join("elsewhere").join("video.mkv");
        write(&real);
        fs::create_dir_all(&library).unwrap();
        let linked_folder = library.join("linked");
        let plain = |path: &Path| text(path).trim_start_matches(r"\\?\").to_owned();
        // A directory symlink needs a privilege; a junction does not.
        let linked = std::os::windows::fs::symlink_dir(real.parent().unwrap(), &linked_folder).is_ok()
            || std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J", &plain(&linked_folder), &plain(real.parent().unwrap())])
                .output().is_ok_and(|output| output.status.success());
        if !linked {
            eprintln!("skipped: this account cannot create a directory link");
            return;
        }
        let through = linked_folder.join("video.mkv");
        assert!(through.is_file());
        let refused = installed_row_file(&paths, text(&through)).unwrap_err();
        assert!(refused.contains("media folder is a link"), "{refused}");
        assert!(delete_installed_for_test(&paths, text(&through), &through, "permanent").is_err());
        let link = library.join("link.mkv");
        if std::os::windows::fs::symlink_file(&real, &link).is_ok() {
            assert!(installed_row_file(&paths, text(&link)).unwrap_err().contains("link or reparse point"));
        }
        assert!(real.is_file());
    }
}
