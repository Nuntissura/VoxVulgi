//! YouTube subscription archive membership in the SurrealDB store.
//!
//! The SurrealDB refresh publication (`surreal_trial_provider_index.surql`) skips every source
//! video that has a `youtube_subscription_archive_member` row for that subscription, so these rows
//! are what keeps a seeded or imported video from being downloaded again. The SQLite build kept the
//! same set in per-subscription yt-dlp archive files; the SurrealDB build never reads those files.
//! Writes here only add rows; an existing member is never changed or removed.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::paths::AppPaths;
use crate::subscriptions::{
    self, YoutubeSubscriptionArchiveSeedSummary, YoutubeSubscriptionRow, YT_DLP_ARCHIVE_FILENAME,
};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

use super::{id_binding, projection, refused};

/// Members written per transaction.
const ARCHIVE_MEMBER_CHUNK: usize = 1_000;

const ARCHIVE_MEMBER_IDS: &str = r#"
LET $sub = IF $subscription.uuid_reference { $subscription.bound } ELSE { string::slice($subscription.bound, 1) };
RETURN { video_ids: (SELECT VALUE video_id FROM youtube_subscription_archive_member WHERE subscription_id = $sub) };
"#;

/// `INSERT OR IGNORE` of the members plus the subscription's archive rollup, like the SQLite
/// `apply_archive_merge_projection` (source `archive_event`, projection marked dirty) or the
/// canonical rebuild (source `canonical_rebuild`).
const ADD_ARCHIVE_MEMBERS: &str = r#"
BEGIN TRANSACTION;
LET $sub = IF $subscription.uuid_reference { $subscription.bound } ELSE { string::slice($subscription.bound, 1) };
LET $created = INSERT IGNORE INTO youtube_subscription_archive_member $videos.map(|$video| {
    id: string::concat(<string> $sub, '__', string::slice($video, 1)),
    subscription_id: $sub, video_id: string::slice($video, 1), discovered_at_ms: $now
}) RETURN VALUE id;
LET $count = (SELECT count() FROM youtube_subscription_archive_member WHERE subscription_id = $sub GROUP ALL)[0].count ?? 0;
UPSERT type::record('youtube_subscription_archive_rollup', crypto::sha256(encoding::json::encode([['str', <string> $sub]])))
    SET subscription_id = $sub, video_count = $count, rebuilt_at_ms = $now, source = $source RETURN NONE;
IF $mark_dirty {
    UPDATE derived_projection_state SET dirty = 1, updated_at_ms = updated_at_ms + 1
        WHERE projection = 'youtube_archive' RETURN NONE;
};
RETURN { created: array::len($created), video_count: $count };
COMMIT TRANSACTION;
"#;

/// Video IDs a scan of the subscription's own folders proves are already downloaded (the
/// SQLite `ensure_youtube_subscription_archive_state` legacy discovery): a yt-dlp archive file
/// left in the output folder and media files named with a video ID directly in that folder.
/// That function also copied every `media_source_membership` ID into the archive; here an archive
/// member suppresses the download, and the SurrealDB refresh records a membership for videos it
/// has only discovered, so copying them would stop pending and failed videos from downloading.
fn archive_admin_folder_evidence(output_dir: &Path) -> HashSet<String> {
    let mut ids = HashSet::new();
    let legacy_archive = output_dir.join(YT_DLP_ARCHIVE_FILENAME);
    if legacy_archive.exists() {
        if let Ok(legacy) = subscriptions::read_archive_file_ids(&legacy_archive) {
            ids.extend(legacy);
        }
    }
    if output_dir.is_dir() {
        for entry in std::fs::read_dir(output_dir).into_iter().flatten().flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            let lower = name.to_ascii_lowercase();
            if [".mkv", ".mp4", ".webm", ".ts", ".m4v"].iter().any(|ext| lower.ends_with(ext)) {
                if let Some(id) = subscriptions::extract_youtube_id_from_filename(&name) {
                    ids.insert(id.to_owned());
                }
            }
        }
    }
    ids
}

impl SurrealTrial {
    pub(super) fn archive_admin_member_ids(&self, subscription_id: &str) -> Result<HashSet<String>, String> {
        let result: Value = projection(
            self.query(ARCHIVE_MEMBER_IDS, json!({"subscription": id_binding(subscription_id)}))?, "video_ids",
        )?;
        serde_json::from_value(result["video_ids"].clone())
            .map_err(|error| format!("Invalid SurrealDB archive members: {error}"))
    }

    /// Adds the given video IDs as archive members of one subscription, in bounded transactions.
    /// Returns how many rows were created; IDs that are already members are left untouched.
    pub(super) fn archive_admin_add_archive_members(
        &self, subscription_id: &str, video_ids: &BTreeSet<String>, source: &str, mark_dirty: bool,
    ) -> Result<usize, String> {
        let valid: Vec<String> = video_ids.iter()
            .filter(|id| !id.trim().is_empty() && id.trim() == id.as_str() && !id.chars().any(char::is_whitespace))
            .map(|id| format!("~{id}"))
            .collect();
        let mut created = 0_usize;
        for chunk in valid.chunks(ARCHIVE_MEMBER_CHUNK) {
            let _writer = self.lock_trial_work()?;
            let outcome: Value = projection(self.query(ADD_ARCHIVE_MEMBERS, json!({
                "subscription": id_binding(subscription_id), "videos": chunk, "now": now_ms(),
                "source": source, "mark_dirty": mark_dirty,
            }))?, "created")?;
            created += outcome["created"].as_u64().ok_or("SurrealDB did not confirm the archive members")? as usize;
        }
        Ok(created)
    }

    /// The subscription's download folder exactly as the SQLite `youtube_subscription_output_dir`
    /// resolves it, including the operator's active drive alias.
    pub(super) fn archive_admin_subscription_output_dir(
        &self, paths: &AppPaths, sub: &YoutubeSubscriptionRow,
    ) -> Result<PathBuf, String> {
        let dir = self.youtube_output_dir(
            paths, &sub.folder_map, sub.output_dir_override.as_deref(), sub.library_id.as_deref(),
        )?;
        crate::root_rebind::resolve_active_alias_path(paths, &dir, false).map_err(|error| error.to_string())
    }

    /// Folder evidence of one subscription plus `video_ids`, merged into its archive members.
    /// Returns `(appended, skipped_existing)` for `video_ids`, like the SQLite archive merge.
    pub(super) fn archive_admin_merge_subscription_archive(
        &self, paths: &AppPaths, sub: &YoutubeSubscriptionRow, video_ids: &HashSet<String>,
    ) -> Result<(usize, usize), String> {
        let output_dir = self.archive_admin_subscription_output_dir(paths, sub)?;
        let mut known = self.archive_admin_member_ids(&sub.id)?;
        let mut additions: BTreeSet<String> = archive_admin_folder_evidence(&output_dir)
            .into_iter().filter(|id| !known.contains(id)).collect();
        known.extend(additions.iter().cloned());
        let mut appended = 0_usize;
        let mut skipped = 0_usize;
        for id in video_ids {
            if known.contains(id) {
                skipped += 1;
            } else {
                appended += 1;
                additions.insert(id.clone());
            }
        }
        if !additions.is_empty() {
            self.archive_admin_add_archive_members(&sub.id, &additions, "archive_event", true)?;
        }
        Ok((appended, skipped))
    }

    /// `youtube_subscriptions_seed_archive_scan`: every YouTube video ID found in media file names
    /// under `scan_dir` becomes an archive member of the matching subscription(s), so the
    /// SurrealDB refresh never downloads it again. No library item is created and no file changes.
    pub fn desktop_seed_archive_from_scan(
        &self, paths: &AppPaths, scan_dir: &Path, subscription_id: Option<String>,
    ) -> Result<YoutubeSubscriptionArchiveSeedSummary, String> {
        let scan_dir = scan_dir.canonicalize().unwrap_or_else(|_| scan_dir.to_path_buf());
        if !scan_dir.exists() || !scan_dir.is_dir() {
            return Err(refused(format!("scan folder not found: {}", scan_dir.to_string_lossy())));
        }
        let mut summary = YoutubeSubscriptionArchiveSeedSummary {
            scanned_dir: scan_dir.to_string_lossy().to_string(),
            archive_files_updated: 0,
            inferred_ids: 0,
            appended_ids: 0,
            skipped_existing_ids: 0,
        };
        let inferred = subscriptions::infer_youtube_ids_from_dir(&scan_dir);
        if inferred.is_empty() {
            return Ok(summary);
        }
        summary.inferred_ids = inferred.len();
        for sub in self.archive_admin_seed_targets(paths, &scan_dir, subscription_id)? {
            let (appended, skipped) = self.archive_admin_merge_subscription_archive(paths, &sub, &inferred)?;
            if appended > 0 {
                summary.archive_files_updated += 1;
            }
            summary.appended_ids = summary.appended_ids.saturating_add(appended);
            summary.skipped_existing_ids = summary.skipped_existing_ids.saturating_add(skipped);
        }
        Ok(summary)
    }

    /// The SQLite `resolve_seed_target_subscriptions`: the named subscription, else the active
    /// subscriptions whose folder contains or lies inside the scan folder, else all active ones.
    fn archive_admin_seed_targets(
        &self, paths: &AppPaths, scan_dir: &Path, subscription_id: Option<String>,
    ) -> Result<Vec<YoutubeSubscriptionRow>, String> {
        if let Some(id) = subscription_id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
            return match self.desktop_youtube_subscription(paths, id)? {
                Some(sub) => Ok(vec![sub]),
                None => Err(refused(format!("subscription not found: {id}"))),
            };
        }
        let mut active: Vec<_> = self.desktop_youtube_subscriptions(paths)?.into_iter().filter(|sub| sub.active).collect();
        let mut matched = Vec::new();
        for sub in &active {
            let output_dir = self.archive_admin_subscription_output_dir(paths, sub)?;
            let output_dir = output_dir.canonicalize().unwrap_or(output_dir);
            if scan_dir.starts_with(&output_dir) || output_dir.starts_with(scan_dir) {
                matched.push(sub.clone());
            }
        }
        if matched.is_empty() {
            matched.append(&mut active);
        }
        Ok(matched)
    }
}
