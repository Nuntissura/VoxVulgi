use super::*;
use subscriptions::{YoutubeChannelRoute, YoutubeSubscriptionSourceIdentity as Feed};

const QUEUE: &str = r#"
BEGIN READ ONLY;
LET $counts = SELECT type, status, count() AS total FROM job
    WHERE track = 'youtube_recurring' AND status IN ['queued','running']
    GROUP BY type, status;
LET $pending = SELECT VALUE params_json FROM job
    WHERE type = 'youtube_subscription_refresh_v1' AND track = 'youtube_recurring' AND status = 'queued';
RETURN { counts: $counts, pending: $pending };
COMMIT;
"#;

impl SurrealTrial {
    pub fn desktop_youtube_subscription_overview(
        &self,
        include_library: bool,
    ) -> Result<Value, String> {
        let library = if include_library {
            Some(self.youtube_library_counts()?)
        } else {
            None
        };
        let rows = self.query(QUEUE, json!({}))?;
        let data = rows
            .iter()
            .find(|row| row["counts"].is_array())
            .ok_or("Missing YouTube queue totals")?;
        let mut queued = std::collections::BTreeSet::new();
        for raw in data["pending"].as_array().ok_or("Missing queued checks")? {
            if let Some(id) = raw
                .as_str()
                .and_then(crate::jobs::youtube_refresh_subscription_id)
            {
                queued.insert(id);
            }
        }
        let mut out = json!({
            "library_counts":library, "queued_check_ids":queued, "checks_queued":0,
            "checks_running":0, "downloads_queued":0, "downloads_running":0
        });
        for row in data["counts"].as_array().ok_or("Missing job counts")? {
            let prefix = match row["type"].as_str() {
                Some("youtube_subscription_refresh_v1") => "checks",
                Some("download_direct_url") => "downloads",
                _ => continue,
            };
            let status = row["status"].as_str().ok_or("Missing job status")?;
            out[format!("{prefix}_{status}")] =
                json!(row["total"].as_u64().ok_or("Missing job total")?);
        }
        Ok(out)
    }

    fn youtube_library_counts(&self) -> Result<HashMap<String, usize>, String> {
        let snapshot = self.desktop_library_collection_snapshot(
            &crate::library::LibraryQueryOptions {
                media_type: Some("video".into()),
                source: Some("youtube".into()),
                ..Default::default()
            },
            false,
        )?;
        let available: HashSet<_> = snapshot.item_ids.into_iter().collect();
        let rows = self.query(r#"
            BEGIN READ ONLY;
            SELECT media_id, library_item_id FROM media_source_identity
                WHERE service = 'youtube' AND library_item_id != NONE AND library_item_id != NULL;
            SELECT media_id, source_subscription_id FROM media_source_membership WHERE service = 'youtube';
            COMMIT;
        "#, json!({}))?;
        let mut parts = rows.iter().filter_map(Value::as_array);
        let mut identities = HashMap::new();
        for row in parts.next().ok_or("Missing YouTube identities")? {
            if let (Some(media), Some(item)) =
                (row["media_id"].as_str(), row["library_item_id"].as_str())
            {
                if available.contains(item) {
                    identities.insert(media, item);
                }
            }
        }
        let mut unique = HashMap::<&str, HashSet<&str>>::new();
        for row in parts.next().ok_or("Missing YouTube memberships")? {
            if let (Some(source), Some(item)) = (
                row["source_subscription_id"].as_str(),
                row["media_id"].as_str().and_then(|id| identities.get(id)),
            ) {
                unique.entry(source).or_default().insert(item);
            }
        }
        Ok(unique
            .into_iter()
            .map(|(id, items)| (id.to_owned(), items.len()))
            .collect())
    }

    pub fn desktop_update_youtube_source(
        &self,
        paths: &AppPaths,
        id: &str,
        title: &str,
        source_url: &str,
        expected_source_url: &str,
        expected_title: &str,
        confirm_same_source: bool,
    ) -> Result<YoutubeSubscriptionRow, String> {
        let title = title.trim();
        if title.is_empty() || title.contains(char::is_control) {
            return Err("Enter a name.".into());
        }
        let writer = self.lock_trial_work()?;
        let mut url = expected_source_url.to_owned();
        if source_url.trim() != expected_source_url {
            url = subscriptions::normalize_youtube_url(source_url.to_string())
                .map_err(|e| e.to_string())?;
            let dest = self.validate_repair(id, expected_source_url, &url, confirm_same_source)?;
            let rows = self.query(
                "SELECT vv_id, source_url FROM youtube_subscription;",
                json!({}),
            )?;
            if rows
                .first()
                .and_then(Value::as_array)
                .ok_or("Missing subscriptions")?
                .iter()
                .any(|row| {
                    row["vv_id"] != id
                        && row["source_url"]
                            .as_str()
                            .and_then(repair_identity)
                            .as_ref()
                            == Some(&dest)
                })
            {
                return Err("That feed already has a subscription.".into());
            }
        }
        let (bound, uuid) = subscription_key(id);
        self.query(UPDATE_SOURCE, json!({
            "bound":bound, "uuid":uuid, "new_title":text_bound(title), "old_title":text_bound(expected_title),
            "old_url":text_bound(expected_source_url), "url":text_bound(&url),
            "changed":url != expected_source_url, "now":now_ms()
        }))?;
        drop(writer);
        self.desktop_youtube_subscription(paths, id)?
            .ok_or("Subscription not found".into())
    }
}

const UPDATE_SOURCE: &str = r#"
BEGIN TRANSACTION;
LET $key = IF $uuid { $bound } ELSE { string::slice($bound,1) };
LET $target = type::record('youtube_subscription', $key);
IF $target.title != string::slice($old_title, 1) OR $target.source_url != string::slice($old_url, 1) {
    THROW 'This subscription changed. Reload before editing.';
};
LET $repair = IF $changed {
    { source_url: string::slice($url,1), last_checked_at_ms: NULL, last_error_at_ms: NULL,
      last_error_message: NULL, consecutive_failures: 0, next_allowed_refresh_at_ms: NULL,
      attention_reason: NULL, last_failure_class: NULL, upstream_total: NULL,
      last_new_found: NULL, last_refresh_queued: NULL }
} ELSE { {} };
LET $revive = IF $changed AND $target.source_status = 'unavailable' {
    { source_status: 'normal', source_status_changed_at_ms: $now, source_status_change_source: 'url_edit' }
} ELSE { {} };
UPDATE $target MERGE object::extend(object::extend($repair, $revive),
    { title: string::slice($new_title,1), updated_at_ms: $now }) RETURN NONE;
COMMIT;
"#;

fn repair_identity(url: &str) -> Option<Feed> {
    let mut feed = subscriptions::youtube_subscription_source_identity(url)?;
    if let Feed::Channel { section, .. } = &mut feed {
        section.get_or_insert_with(|| "videos".into());
    }
    Some(feed)
}

impl SurrealTrial {
    fn validate_repair(
        &self,
        id: &str,
        old: &str,
        new: &str,
        confirmed: bool,
    ) -> Result<Feed, String> {
        let dest =
            repair_identity(new).ok_or("Enter a YouTube channel, Shorts or playlist link.")?;
        let source = repair_identity(old);
        if !confirmed {
            return Err("Confirm that this link belongs to the same source.".into());
        }
        if source.as_ref() == Some(&dest) {
            return Ok(dest);
        }
        let (
            Some(Feed::Channel {
                route: original,
                section,
                query,
            }),
            Feed::Channel {
                route: replacement,
                section: tab,
                query: params,
            },
        ) = (source, &dest)
        else {
            return Err("A different playlist or channel needs its own subscription.".into());
        };
        if &section != tab || &query != params || matches!(original, YoutubeChannelRoute::Id(_)) {
            return Err(
                "Keep the same channel and tab. Subscribe separately to a different feed.".into(),
            );
        }
        let YoutubeChannelRoute::Id(channel) = replacement else {
            return Err("For a changed handle, use the channel’s youtube.com/channel/UC… link so the archive can verify it.".into());
        };
        let rows = self.query(r#"
            BEGIN READ ONLY;
            LET $media = SELECT VALUE media_id FROM media_source_membership
                WHERE service = 'youtube' AND <string>source_subscription_id = string::slice($sid, 1);
            RETURN array::distinct((SELECT VALUE uploader_id FROM media_provider_metadata
                WHERE service = 'youtube' AND media_id IN $media AND type::is_string(uploader_id)
                AND string::starts_with(uploader_id, 'UC') AND string::len(uploader_id) = 24));
            COMMIT;
        "#, json!({"sid": text_bound(id)}))?;
        let ids = rows
            .iter()
            .find_map(Value::as_array)
            .ok_or("Missing channel history")?;
        if ids.len() != 1 || ids[0] != channel.as_str() {
            return Err("The archive can’t verify this channel ID. Keep the saved link or add a separate subscription.".into());
        }
        Ok(dest)
    }
}

impl SurrealTrial {
    pub fn desktop_library_file_actions(&self, item_ids: &[String]) -> Result<Value, String> {
        let mut available = Vec::new();
        let mut restore = Vec::new();
        for chunk in item_ids.chunks(500) {
            let rows = self.query(r#"
                BEGIN READ ONLY;
                LET $records = SELECT vv_id, file_status FROM $item_ids.map(|$key| type::record('library_item', $key))
                    WHERE vv_id != NONE;
                LET $present = SELECT VALUE vv_id FROM $records WHERE file_status = 'available';
                LET $removed = SELECT VALUE vv_id FROM $records WHERE file_status = 'operator_deleted';
                LET $matches = SELECT media_id, library_item_id FROM media_source_identity
                    WHERE service = 'youtube' AND library_item_id IN $removed AND canonical_url != NONE AND canonical_url != NULL;
                LET $blocked = SELECT VALUE media_id FROM playlist_exclusion WHERE service = 'youtube'
                    AND media_id IN $matches.media_id AND (restored_at_ms = NONE OR restored_at_ms = NULL);
                RETURN { available: $present, ids: array::distinct((SELECT VALUE library_item_id FROM $matches WHERE media_id NOT IN $blocked)) };
                COMMIT;
            "#, json!({"item_ids":chunk}))?;
            let result = rows
                .iter()
                .find(|r| r["available"].is_array())
                .ok_or("Missing selected library items")?;
            available.extend_from_slice(
                result["available"]
                    .as_array()
                    .ok_or("Missing file status")?,
            );
            restore.extend_from_slice(
                result["ids"]
                    .as_array()
                    .ok_or("Missing replacement sources")?,
            );
        }
        Ok(json!({"available":available,"ids":restore}))
    }
}
