//! `subscription_projections_rebuild` and the subscription activity rollup over the SurrealDB
//! store. In this build `youtube_subscription_archive_member` is the canonical archive (the
//! worker adds a row per completed subscription download), so a rebuild only adds members found in
//! the canonical archive files of the profile and repairs the rollup counts: it never deletes a
//! membership row.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};

use crate::paths::AppPaths;
use crate::subscriptions::{self, SubscriptionDownloadActivityRow};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

use super::{id_binding, projection, rows};

/// Subscriptions with an unresolved archive-merge failure of an uncommitted intent; the SQLite
/// rebuild leaves their projection untouched.
const QUARANTINED_SUBSCRIPTIONS: &str = r#"
SELECT VALUE <string> subscription_id FROM youtube_archive_merge_intent_failure
    WHERE (resolved_at_ms = NONE OR resolved_at_ms = NULL) AND type::record('youtube_archive_merge_intent',
        crypto::sha256(encoding::json::encode([['str', <string> intent_id]]))).phase != 'committed';
"#;

const REPAIR_ARCHIVE_ROLLUPS: &str = r#"
BEGIN TRANSACTION;
LET $counts = SELECT subscription_id, count() AS video_count FROM youtube_subscription_archive_member GROUP BY subscription_id;
LET $stale = SELECT VALUE id FROM youtube_subscription_archive_rollup
    WHERE <string> subscription_id NOT IN $counts.map(|$row| <string> $row.subscription_id);
FOR $row IN $counts {
    UPSERT type::record('youtube_subscription_archive_rollup',
            crypto::sha256(encoding::json::encode([['str', <string> $row.subscription_id]])))
        SET subscription_id = $row.subscription_id, video_count = $row.video_count, rebuilt_at_ms = $now,
            source = 'canonical_rebuild' RETURN NONE;
};
UPDATE $stale SET video_count = 0, rebuilt_at_ms = $now, source = 'canonical_rebuild' RETURN NONE;
UPDATE derived_projection_state SET dirty = $dirty WHERE projection = 'youtube_archive' RETURN NONE;
RETURN { repaired: array::len($counts) };
COMMIT TRANSACTION;
"#;

/// The SQLite activity rollup writers: a full rebuild replaces every row (`canonical_rebuild`);
/// a job-event refresh rewrites only the named subscriptions and drops a row with nothing left
/// queued or running (`job_event`).
const WRITE_ACTIVITY_ROLLUPS: &str = r#"
BEGIN TRANSACTION;
LET $key = |$sub| crypto::sha256(encoding::json::encode([['str', <string> $sub]]));
LET $id = |$binding| IF $binding.uuid_reference { $binding.bound } ELSE { string::slice($binding.bound, 1) };
LET $keep_ids = $keep.map(|$bound| string::slice($bound, 1));
LET $clear_ids = $clear.map(|$bound| string::slice($bound, 1));
IF $full {
    DELETE subscription_activity_rollup WHERE <string> subscription_id NOT IN $keep_ids RETURN NONE;
} ELSE {
    DELETE subscription_activity_rollup WHERE <string> subscription_id IN $clear_ids RETURN NONE;
};
FOR $row IN $rows {
    UPSERT type::record('subscription_activity_rollup', $key($id($row.subscription)))
        SET subscription_id = $id($row.subscription), queued = $row.queued, running = $row.running,
            succeeded = $row.succeeded, failed = $row.failed,
            current_title = IF $row.current_title = NULL { NULL } ELSE { string::slice($row.current_title, 1) },
            current_progress = $row.current_progress, rebuilt_at_ms = $now, source = $source RETURN NONE;
};
UPDATE derived_projection_state SET dirty = IF $full { 0 } ELSE { 1 },
    updated_at_ms = IF $full { updated_at_ms } ELSE { updated_at_ms + 1 }
    WHERE projection = 'subscription_activity' RETURN NONE;
RETURN { written: array::len($rows) };
COMMIT TRANSACTION;
"#;

impl SurrealTrial {
    /// Rewrites the activity rollup from the live job state. `None` rebuilds every row; `Some`
    /// refreshes only those subscriptions, as the SQLite job-event writer does.
    pub(super) fn archive_admin_refresh_activity_rollups(
        &self, only: Option<&HashSet<String>>,
    ) -> Result<Vec<SubscriptionDownloadActivityRow>, String> {
        if only.is_some_and(HashSet::is_empty) {
            return Ok(Vec::new());
        }
        let live = self.desktop_subscription_download_activity()?;
        let selected: Vec<&SubscriptionDownloadActivityRow> = live.iter()
            .filter(|row| only.is_none_or(|ids| ids.contains(&row.subscription_id)))
            .filter(|row| only.is_none() || row.queued + row.running > 0)
            .collect();
        let rows_json: Vec<Value> = selected.iter().map(|row| json!({
            "subscription": id_binding(&row.subscription_id), "queued": row.queued, "running": row.running,
            "succeeded": row.succeeded, "failed": row.failed,
            "current_title": row.current_title.as_deref().map(|title| format!("~{title}")),
            "current_progress": row.current_progress,
        })).collect();
        let keep: Vec<String> = selected.iter().map(|row| format!("~{}", row.subscription_id)).collect();
        let clear: Vec<String> = only.map(|ids| ids.iter().filter(|id| !selected.iter().any(|row| &row.subscription_id == *id))
            .map(|id| format!("~{id}")).collect()).unwrap_or_default();
        let _writer = self.lock_trial_work()?;
        let outcome: Value = projection(self.query(WRITE_ACTIVITY_ROLLUPS, json!({
            "full": only.is_none(), "rows": rows_json, "now": now_ms(), "keep": keep, "clear": clear,
            "source": if only.is_none() { "canonical_rebuild" } else { "job_event" },
        }))?, "written")?;
        if outcome["written"].as_u64() != Some(selected.len() as u64) {
            return Err("SurrealDB did not confirm the activity rollup".into());
        }
        Ok(selected.into_iter().cloned().collect())
    }

    /// `subscription_projections_rebuild`: adds archive members present in the profile's
    /// canonical archive files, repairs every archive rollup count from the members, and rebuilds
    /// the activity rollup from the live job state.
    pub fn desktop_rebuild_subscription_projections(&self, paths: &AppPaths) -> Result<Value, String> {
        let quarantined: HashSet<String> = rows::<String>(self.query(QUARANTINED_SUBSCRIPTIONS, json!({}))?)?
            .into_iter().collect();
        let canonical: HashMap<String, HashSet<String>> = subscriptions::compute_youtube_subscriptions_archive_stats(paths)
            .map_err(|error| error.to_string())?;
        let mut ordered: Vec<_> = canonical.into_iter().filter(|(id, _)| !quarantined.contains(id)).collect();
        ordered.sort_by(|left, right| left.0.cmp(&right.0));
        for (subscription_id, ids) in ordered {
            if ids.is_empty() {
                continue;
            }
            let known = self.archive_admin_member_ids(&subscription_id)?;
            let missing: BTreeSet<String> = ids.into_iter().filter(|id| !known.contains(id)).collect();
            if !missing.is_empty() {
                self.archive_admin_add_archive_members(&subscription_id, &missing, "canonical_rebuild", false)?;
            }
        }
        {
            let _writer = self.lock_trial_work()?;
            let outcome: Value = projection(self.query(REPAIR_ARCHIVE_ROLLUPS, json!({
                "now": now_ms(), "dirty": i64::from(!quarantined.is_empty()),
            }))?, "repaired")?;
            if !outcome["repaired"].is_u64() {
                return Err("SurrealDB did not confirm the archive rollup repair".into());
            }
        }
        let archive = self.desktop_youtube_archive_stats()?;
        let activity = self.archive_admin_refresh_activity_rollups(None)?;
        Ok(json!({
            "archive_subscription_count": archive.len(),
            "activity_subscription_count": activity.len(),
            "reconciled_at_ms": now_ms(),
        }))
    }
}
