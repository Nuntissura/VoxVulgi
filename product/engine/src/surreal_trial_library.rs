use serde_json::{json, Value};

use super::{library::classify_direct_download_execution, surreal_trial::SurrealTrial};

const PLAYLISTS: &str = "SELECT vv_id AS id, title, source_url, active, source_status \
                        FROM youtube_subscription ORDER BY title ASC, id ASC; \
                        SELECT VALUE source_subscription_id FROM media_source_membership \
                        WHERE source_kind = 'playlist' GROUP BY source_subscription_id;";

const PLAYLIST_ITEMS: &str = r#"
BEGIN READ ONLY;
LET $playlist = SELECT source_url FROM ONLY type::record('youtube_subscription', $playlist_id);
LET $ids = SELECT VALUE
    type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id
    FROM media_source_membership
    WHERE source_subscription_id = $playlist_id AND source_kind = 'playlist';
LET $records = array::distinct($ids).filter(|$id| $id != NONE AND $id != NULL)
    .map(|$id| type::record('library_item', $id));
LET $counts = SELECT count() AS total FROM $records WHERE file_status = 'available' GROUP ALL;
LET $items = SELECT vv_id AS id, created_at_ms, title, media_path, file_status, source_uri,
    thumbnail_path, duration_ms
    FROM $records WHERE file_status = 'available'
    ORDER BY created_at_ms DESC, id ASC LIMIT $limit START $offset;
RETURN { playlist: $playlist, items: $items, total: $counts[0].total ?? 0, has_membership: array::len($ids) > 0 };
COMMIT;
"#;

fn is_playlist(row: &Value) -> bool {
    row["source_url"]
        .as_str()
        .and_then(|url| classify_direct_download_execution(url, None))
        .is_some_and(|classification| classification.origin_kind == "playlist")
}

impl SurrealTrial {
    pub fn playlists(&self) -> Result<Value, String> {
        let results = self.query(PLAYLISTS, json!({}))?;
        let rows = results
            .first()
            .and_then(Value::as_array)
            .ok_or("SurrealDB did not return a playlist list")?;
        let membership: std::collections::HashSet<_> = results.get(1).and_then(Value::as_array)
            .ok_or("SurrealDB did not return playlist membership")?
            .iter().filter_map(Value::as_str).collect();
        let playlists = rows.iter().filter(|row| {
            is_playlist(row) || row["id"].as_str().is_some_and(|id| membership.contains(id))
        }).cloned().collect();
        Ok(Value::Array(playlists))
    }

    pub fn playlist_items(&self, playlist_id: &str, limit: usize, offset: usize) -> Result<Value, String> {
        let playlist_id = playlist_id.trim();
        if playlist_id.is_empty() || playlist_id.len() > 256 {
            return Err("A playlist ID must be between 1 and 256 bytes".into());
        }
        if !(1..=500).contains(&limit) || offset > i64::MAX as usize {
            return Err("Playlist page size must be 1 through 500 and the offset must fit in a signed integer".into());
        }
        let results = self.query(
            PLAYLIST_ITEMS,
            json!({"playlist_id": playlist_id, "limit": limit, "offset": offset}),
        )?;
        let page = results
            .iter()
            .find(|result| result.get("items").is_some())
            .ok_or("SurrealDB did not return a playlist page")?;
        if page["playlist"].is_null()
            || (!is_playlist(&page["playlist"]) && page["has_membership"] != true)
        {
            return Err("Playlist was not found in the imported subscriptions".into());
        }
        let total = page["total"].as_u64().ok_or("Invalid playlist total")?;
        let items = page["items"].as_array().ok_or("Invalid playlist items")?;
        Ok(json!({"playlist_id": playlist_id, "items": items, "total": total, "limit": limit, "offset": offset}))
    }
}
