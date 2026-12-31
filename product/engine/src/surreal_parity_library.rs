//! WP-0353 command parity (library): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_library.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::library::{self, DownloadLineageBackfillState, LibraryItem, YoutubeSingleHistoryPage};
use crate::paths::AppPaths;
use crate::subscriptions::{
    self, SubscriptionsExportReceipt, YoutubeSubscriptionUpsert, YoutubeSubscriptionVideos,
    YoutubeSubscriptionsExportEntry, YoutubeSubscriptionsExportFile, YoutubeSubscriptionsExportSummary,
    YoutubeSubscriptionsImportSummary,
};
use crate::surreal_desktop_library::{
    apply_contexts, search, ItemContext, FILE_COLUMNS, HYDRATION_CONTEXT, MEDIA_COLUMNS, SUBSCRIPTION_SCOPE,
};
use crate::surreal_desktop_localization::{identifier_binding, localization_profile_file};
use crate::surreal_desktop_subscriptions::REPLACE_GROUP_MEMBERSHIPS;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::video_libraries::{self, VideoLibraryRow, VideoLibraryUpsert};

const MAX_YOUTUBE_SINGLE_HISTORY_PAGE: usize = 500;
const MAX_SUBSCRIPTION_VIDEOS_LIMIT: usize = 500;
const MAX_CANDIDATE_PAGE: usize = 1_000;
const MAX_OFFSET: usize = 1_000_000_000;

/// The durable single-video lineage rows select the history; `library_item` is only read by
/// record id, so the page never scans the library table.
const SINGLE_HISTORY_SCOPE: &str = r#"
LET $lineage_ids = SELECT VALUE item_id FROM library_download_lineage
    WHERE service = 'youtube' AND origin_kind = 'single' AND work_track = 'youtube_single';
LET $lineage_scope = array::distinct($lineage_ids).filter(|$id| $id != NONE AND $id != NULL)
    .map(|$id| type::record('library_item', $id));
"#;

/// Same definition as the SQLite `download_lineage_backfill_state`: succeeded direct downloads
/// after the stored job-rowid cursor whose library item exists and has no lineage row.
const SINGLE_HISTORY_BACKFILL: &str = r#"
LET $cursor_text = meta:library_download_lineage_backfill_v1_last_job_rowid.value;
LET $cursor = IF type::is_string($cursor_text) AND string::matches($cursor_text, '^[0-9]{1,18}$') {
    <int> $cursor_text
} ELSE { 0 };
LET $backfill_items = SELECT VALUE item_id FROM job
    WHERE type = 'download_direct_url' AND status = 'succeeded'
        AND vv_sqlite_rowid > $cursor AND item_id != NONE AND item_id != NULL;
LET $remaining = array::len($backfill_items.filter(|$id|
    type::record('library_item', $id).vv_id != NONE
    AND type::record('library_download_lineage', $id).item_id = NONE));
"#;

/// The SQLite `youtube_video_candidate` flag has no SurrealDB writer, so rows created after the
/// migration (no flag) are classified with the predicate the SQLite triggers applied.
const YOUTUBE_VIDEO_PREDICATE: &str = "(string::matches(source_uri ?? '', '(?i-u:youtube[.]com|youtu[.]be)') \
    OR string::matches(source_type ?? '', '(?i-u:youtube)')) \
    AND ((width != NONE AND width != NULL) OR (height != NONE AND height != NULL) \
        OR (video_codec != NONE AND video_codec != NULL) \
        OR string::matches(media_path ?? '', '(?i-u:[.](mp4|mkv|webm|mov))$'))";

const SUBSCRIPTION_THUMBNAILS: &str = r#"
BEGIN READ ONLY;
LET $sids = $subscriptions.map(|$binding|
    IF $binding.uuid_reference { $binding.bound } ELSE { string::slice($binding.bound, 1) });
LET $known = $sids.filter(|$sid| type::record('youtube_subscription', $sid).vv_id != NONE);
LET $members = SELECT source_subscription_id AS sid,
    type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id AS item_id
    FROM media_source_membership WHERE source_subscription_id IN $known AND service = 'youtube';
LET $linked = $members.filter(|$row| $row.item_id != NONE AND $row.item_id != NULL);
LET $candidates = SELECT sid, <string> item_id AS item_id,
    type::record('library_item', item_id).{ created_at_ms, file_status, thumbnail_path } AS item FROM $linked;
LET $ranked = SELECT sid, item_id, item.created_at_ms AS created_at_ms FROM $candidates
    WHERE item.file_status = 'available' AND string::trim(item.thumbnail_path ?? '') != ''
    ORDER BY created_at_ms DESC, item_id ASC;
LET $best = SELECT sid, array::first(array::group(item_id)) AS item_id FROM $ranked GROUP BY sid;
RETURN { thumbnails: $best.map(|$row| { subscription_id: <string> $row.sid, item_id: $row.item_id }) };
COMMIT;
"#;

const SET_THUMBNAIL_PATH: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
UPDATE type::record('library_item', $id)
    SET thumbnail_path = IF $path = NULL { NULL } ELSE { string::slice($path, 1) }
    WHERE vv_id != NONE RETURN NONE;
"#;

const UPSERT_VIDEO_LIBRARY: &str = r#"
BEGIN TRANSACTION;
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $name = string::slice($name_bound, 1);
LET $root = string::slice($root_bound, 1);
LET $by_id = SELECT VALUE id FROM video_library WHERE <string> vv_id = <string> $id LIMIT 1;
LET $by_root = SELECT VALUE id FROM video_library WHERE root_path = $root LIMIT 2;
LET $conflict = IF array::len($by_root) > 1 { 'duplicate_root' }
    ELSE IF $by_id[0] != NONE AND $by_root[0] != NONE AND $by_id[0] != $by_root[0] { 'root_in_use' }
    ELSE { NONE };
LET $saved = IF $conflict != NONE { NONE }
    ELSE IF $by_id[0] != NONE {
        UPDATE $by_id[0] SET name = $name, root_path = $root, active = 1, updated_at_ms = $now RETURN NONE;
        $by_id[0]
    } ELSE IF $by_root[0] != NONE {
        UPDATE $by_root[0] SET name = $name, active = 1, updated_at_ms = $now RETURN NONE;
        $by_root[0]
    } ELSE {
        LET $record = type::record('video_library', $id);
        CREATE $record CONTENT {
            vv_id: <string> $id, name: $name, root_path: $root, active: 1, kind: 'custom',
            created_at_ms: $now, updated_at_ms: $now
        } RETURN NONE;
        $record
    };
LET $saved_id = IF $saved != NONE { <string> $saved.vv_id } ELSE { NONE };
LET $selected = meta:active_video_library_id.value;
IF $saved_id != NONE AND ($set_active OR $selected = NONE OR $selected = NULL) {
    UPSERT meta:active_video_library_id SET key = 'active_video_library_id', value = $saved_id RETURN NONE;
};
RETURN { video_library_upsert: true, conflict: $conflict, saved_id: $saved_id };
COMMIT TRANSACTION;
"#;

const SET_ACTIVE_VIDEO_LIBRARY: &str = r#"
BEGIN TRANSACTION;
LET $id = string::slice($id_bound, 1);
LET $rows = SELECT VALUE active FROM video_library WHERE <string> vv_id = $id LIMIT 1;
LET $state = IF array::len($rows) = 0 { 'missing' }
    ELSE IF $rows[0] = 1 OR $rows[0] = true { 'active' } ELSE { 'disabled' };
IF $state = 'active' {
    UPSERT meta:active_video_library_id SET key = 'active_video_library_id', value = $id RETURN NONE;
};
RETURN { video_library_state: $state };
COMMIT TRANSACTION;
"#;

/// Registry-row removal with the SQLite follow-up steps (re-point the active library, recreate
/// the default when none remain). A library that subscriptions or library items still reference
/// is left untouched; only `video_library` and `meta:active_video_library_id` are ever written.
const REMOVE_VIDEO_LIBRARY: &str = r#"
BEGIN TRANSACTION;
LET $id = string::slice($id_bound, 1);
LET $rows = SELECT VALUE id FROM video_library WHERE <string> vv_id = $id;
LET $subscriptions = IF array::len($rows) = 0 { [] } ELSE {
    SELECT VALUE vv_id FROM youtube_subscription
        WHERE library_id != NONE AND library_id != NULL AND <string> library_id = $id
};
LET $items = IF array::len($rows) = 0 { [] } ELSE {
    SELECT VALUE vv_id FROM library_item
        WHERE library_id != NONE AND library_id != NULL AND <string> library_id = $id LIMIT 1
};
LET $referenced = array::len($subscriptions) > 0 OR array::len($items) > 0;
IF !$referenced {
    DELETE $rows RETURN NONE;
    LET $selected = meta:active_video_library_id.value;
    IF $selected != NONE AND $selected != NULL AND <string> $selected = $id {
        LET $next = SELECT vv_id, updated_at_ms FROM video_library
            WHERE active = 1 OR active = true ORDER BY updated_at_ms DESC LIMIT 1;
        IF array::len($next) = 1 {
            UPSERT meta:active_video_library_id
                SET key = 'active_video_library_id', value = <string> $next[0].vv_id RETURN NONE;
        } ELSE {
            DELETE meta:active_video_library_id RETURN NONE;
        };
    };
    LET $remaining = SELECT VALUE vv_id FROM video_library;
    IF array::len($remaining) = 0 {
        CREATE type::record('video_library', 'default-video-library') CONTENT {
            vv_id: 'default-video-library', name: 'Default video library',
            root_path: string::slice($default_root, 1), active: 1, kind: 'default',
            created_at_ms: $now, updated_at_ms: $now
        } RETURN NONE;
        UPSERT meta:active_video_library_id
            SET key = 'active_video_library_id', value = 'default-video-library' RETURN NONE;
    };
};
RETURN { video_library_removed: !$referenced, subscriptions: array::len($subscriptions),
    items: array::len($items) > 0 };
COMMIT TRANSACTION;
"#;

#[derive(Deserialize)]
struct SingleHistoryResult {
    canonical_total: usize,
    filtered_total: usize,
    items: Vec<LibraryItem>,
    contexts: Vec<ItemContext>,
    cursor_job_rowid: i64,
    remaining_candidates: usize,
}

#[derive(Deserialize)]
struct SubscriptionVideosResult {
    known: bool,
    downloaded: Vec<LibraryItem>,
    deleted: Vec<LibraryItem>,
    downloaded_contexts: Vec<ItemContext>,
    deleted_contexts: Vec<ItemContext>,
    pending: Vec<PendingJob>,
}

#[derive(Deserialize)]
struct PendingJob {
    target_title: Option<String>,
    params_json: Option<String>,
}

#[derive(Deserialize)]
struct ThumbnailProjection {
    subscription_id: String,
    item_id: Option<String>,
}

#[derive(Deserialize)]
struct VideoLibraryRemoval {
    video_library_removed: bool,
    subscriptions: usize,
    items: bool,
}

fn text_bound(value: &str) -> String {
    format!("~{value}")
}

fn projection<T: serde::de::DeserializeOwned>(results: Vec<Value>, field: &str, what: &str) -> Result<T, String> {
    let row = results.into_iter().find(|row| row.get(field).is_some())
        .ok_or_else(|| format!("SurrealDB did not return {what}"))?;
    serde_json::from_value(row).map_err(|error| format!("Invalid SurrealDB {what}: {error}"))
}

fn single_history_statement(searching: bool, descending: bool) -> String {
    let direction = if descending { "DESC" } else { "ASC" };
    let select_page = if searching {
        format!(r#"
LET $items = $history;
{HYDRATION_CONTEXT}
LET $scope_ids = $history.id;
LET $scope = $scope_ids.map(|$id| type::record('library_item', $id));
{display_title}{matchers}{hits}
LET $matched = $history.filter(|$item| $item.id IN $search_hits);
LET $page = array::slice($matched, $offset, $end);
"#, display_title = search::DISPLAY_TITLE, matchers = search::FIELD_MATCHERS, hits = search::SCOPED_SEARCH_HITS)
    } else {
        format!(r#"
LET $matched = $history;
LET $items = array::slice($matched, $offset, $end);
{HYDRATION_CONTEXT}
LET $page = $items;
"#)
    };
    format!(r#"
BEGIN READ ONLY;
{SINGLE_HISTORY_SCOPE}
LET $history = SELECT {MEDIA_COLUMNS}, {FILE_COLUMNS}, <string> vv_id AS item_order,
    type::record('library_download_lineage', vv_id).item_created_at_ms ?? created_at_ms AS sort_at
    FROM $lineage_scope WHERE vv_id != NONE AND file_status = 'available'
    ORDER BY sort_at {direction}, item_order {direction};
{select_page}
LET $contexts = $page.map(|$item| $resolve_context($item.id));
{SINGLE_HISTORY_BACKFILL}
RETURN {{ canonical_total: array::len($lineage_ids), filtered_total: array::len($matched),
    items: $page, contexts: $contexts, cursor_job_rowid: $cursor, remaining_candidates: $remaining }};
COMMIT;
"#)
}

fn subscription_videos_statement() -> String {
    format!(r#"
BEGIN READ ONLY;
LET $subscription_id = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
LET $known = type::record('youtube_subscription', $subscription_id).vv_id != NONE;
{SUBSCRIPTION_SCOPE}
LET $downloaded = SELECT {MEDIA_COLUMNS}, {FILE_COLUMNS} FROM $scope
    WHERE vv_id != NONE AND file_status = 'available' ORDER BY created_at_ms DESC LIMIT $limit;
LET $deleted = SELECT {MEDIA_COLUMNS}, {FILE_COLUMNS} FROM $scope
    WHERE vv_id != NONE AND file_status IN ['operator_deleted', 'delete_pending']
    ORDER BY created_at_ms DESC LIMIT $limit;
LET $items = array::concat($downloaded, $deleted);
{HYDRATION_CONTEXT}
LET $pending = SELECT target_title, params_json, created_at_ms FROM job
    WHERE type = 'download_direct_url' AND status = 'queued'
        AND string::contains(params_json ?? '', string::slice($needle, 1))
    ORDER BY created_at_ms DESC LIMIT $limit;
RETURN {{ known: $known, downloaded: $downloaded, deleted: $deleted,
    downloaded_contexts: $downloaded.map(|$item| $resolve_context($item.id)),
    deleted_contexts: $deleted.map(|$item| $resolve_context($item.id)), pending: $pending }};
COMMIT;
"#)
}

fn import_subscription_statement() -> String {
    format!(r#"
BEGIN TRANSACTION;
LET $settings = object::from_entries(object::entries($fields).map(|$field| [
    $field[0], IF type::is_string($field[1]) AND string::starts_with($field[1], '~') {{
        string::slice($field[1], 1)
    }} ELSE {{ $field[1] }}
]));
LET $matches = SELECT VALUE id FROM youtube_subscription WHERE source_url = $settings.source_url LIMIT 2;
LET $ambiguous = array::len($matches) > 1;
LET $existing = $matches[0];
LET $target = $existing ?? type::record('youtube_subscription', $new_id);
IF !$ambiguous {{
    IF $existing = NONE {{
        CREATE $target CONTENT object::extend($settings, {{
            vv_id: $new_id, library_id: NULL,
            active: IF $status = 'deleted' {{ 0 }} ELSE {{ $settings.active }},
            -- What the file records as switched off does not start downloading.
            stopped_at_ms: IF $status = 'deleted' OR $settings.active = 0 {{ $now }} ELSE {{ NULL }},
            stopped_by: IF $status = 'deleted' OR $settings.active = 0 {{ 'existing_setting' }} ELSE {{ NULL }},
            source_status: $status,
            source_status_changed_at_ms: IF $status = 'normal' {{ NULL }} ELSE {{ $now }},
            source_status_change_source: IF $status = 'normal' {{ NULL }} ELSE {{ 'operator_import' }},
            consecutive_failures: 0, created_at_ms: $now, updated_at_ms: $now
        }}) RETURN NONE;
    }} ELSE {{
        LET $old_status = $target.source_status ?? 'normal';
        -- An import never stops and never restarts a subscription that is already here.
        LET $deleted = $old_status = 'deleted';
        LET $changed = $status = 'unavailable' AND $old_status NOT IN ['unavailable', 'deleted'];
        UPDATE $target MERGE object::extend($settings, {{
            active: $target.active,
            source_status: IF $deleted {{ 'deleted' }}
                ELSE IF $status = 'unavailable' {{ 'unavailable' }} ELSE {{ $old_status }},
            source_status_changed_at_ms: IF $changed {{ $now }} ELSE {{ $target.source_status_changed_at_ms }},
            source_status_change_source: IF $changed {{ 'operator_import' }}
                ELSE {{ $target.source_status_change_source }},
            updated_at_ms: $now
        }}) RETURN NONE;
    }};
    LET $id = $target.vv_id;
    {REPLACE_GROUP_MEMBERSHIPS}
}};
RETURN {{ subscription_import: true, ambiguous: $ambiguous, existed: $existing != NONE }};
COMMIT TRANSACTION;
"#)
}

fn export_entries(rows: &[subscriptions::YoutubeSubscriptionRow]) -> Vec<YoutubeSubscriptionsExportEntry> {
    rows.iter().map(|row| YoutubeSubscriptionsExportEntry {
        title: row.title.clone(),
        source_url: row.source_url.clone(),
        folder_map: Some(row.folder_map.clone()),
        output_dir_override: row.output_dir_override.clone(),
        use_browser_cookies: row.use_browser_cookies,
        browser_cookie_source: row.browser_cookie_source.clone(),
        active: row.active,
        source_status: row.source_status.clone(),
        preset_id: row.preset_id.clone(),
        group_ids: row.group_ids.clone(),
        refresh_interval_minutes: Some(row.refresh_interval_minutes),
    }).collect()
}

impl SurrealTrial {
    /// Canonical, paged YouTube single-video history (SQLite: `library::list_youtube_single_history`).
    pub fn desktop_youtube_single_history(
        &self, limit: usize, offset: usize, query: Option<&str>, direction: Option<&str>,
    ) -> Result<YoutubeSingleHistoryPage, String> {
        let literal_search = search::literal_search(query);
        let descending = !direction.is_some_and(|value| value.trim().eq_ignore_ascii_case("asc"));
        let limit = limit.clamp(1, MAX_YOUTUBE_SINGLE_HISTORY_PAGE);
        let offset = offset.min(MAX_OFFSET);
        let results = self.query(
            &single_history_statement(literal_search.is_some(), descending),
            json!({"offset": offset, "end": offset + limit, "literal_search": literal_search}),
        )?;
        let SingleHistoryResult {
            canonical_total, filtered_total, mut items, contexts, cursor_job_rowid, remaining_candidates,
        } = projection(results, "canonical_total", "the single-video history")?;
        apply_contexts(&mut items, contexts, true)?;
        Ok(YoutubeSingleHistoryPage {
            canonical_total,
            filtered_total,
            unclassified_total: None,
            items,
            backfill: DownloadLineageBackfillState {
                complete: remaining_candidates == 0,
                has_more: remaining_candidates > 0,
                cursor_job_rowid,
                remaining_candidates,
            },
        })
    }

    /// YouTube-looking video items without a lineage row (SQLite:
    /// `library::count_youtube_single_unclassified`).
    pub fn desktop_youtube_single_unclassified_total(&self) -> Result<usize, String> {
        let results = self.query(&format!(
            "SELECT count() AS total FROM library_item \
             WHERE (youtube_video_candidate = 1 \
                    OR (youtube_video_candidate = NONE AND {YOUTUBE_VIDEO_PREDICATE})) \
               AND type::record('library_download_lineage', vv_id).item_id = NONE GROUP ALL;"
        ), json!({}))?;
        let rows = results.first().and_then(Value::as_array)
            .ok_or("SurrealDB did not return the unclassified single-video count")?;
        Ok(rows.first().and_then(|row| row["total"].as_u64()).unwrap_or(0) as usize)
    }

    /// Paged YouTube-looking video items, newest first (SQLite:
    /// `library::list_youtube_video_candidates`).
    pub fn desktop_list_youtube_video_candidates(
        &self, limit: usize, offset: usize,
    ) -> Result<Vec<LibraryItem>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        if limit > MAX_CANDIDATE_PAGE || offset > MAX_OFFSET {
            return Err(format!(
                "YouTube candidate page size must be at most {MAX_CANDIDATE_PAGE} and offset at most {MAX_OFFSET}"
            ));
        }
        let results = self.query(&format!(
            "SELECT {MEDIA_COLUMNS} FROM library_item WHERE {YOUTUBE_VIDEO_PREDICATE} \
             ORDER BY created_at_ms DESC LIMIT $limit START $offset;"
        ), json!({"limit": limit, "offset": offset}))?;
        let rows = results.into_iter().next().ok_or("SurrealDB did not return YouTube video candidates")?;
        serde_json::from_value(rows).map_err(|error| format!("Invalid SurrealDB library data: {error}"))
    }

    /// Newest available item with a recorded thumbnail per subscription (SQLite:
    /// `subscription_thumbnails::project`). Unknown subscriptions and subscriptions without an
    /// eligible item map to `None`; output order follows the request.
    pub fn desktop_subscription_thumbnail_projection(
        &self, ids: &[String],
    ) -> Result<Vec<(String, Option<String>)>, String> {
        let ids = crate::subscription_thumbnails::normalized_ids(
            ids, crate::subscription_thumbnails::MAX_PROJECTION_IDS,
        ).map_err(|error| error.to_string())?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let bindings: Vec<Value> = ids.iter().map(|id| identifier_binding(id)).collect();
        let results = self.query(SUBSCRIPTION_THUMBNAILS, json!({"subscriptions": bindings}))?;
        let rows = results.into_iter().find_map(|mut row| row.get_mut("thumbnails").map(Value::take))
            .ok_or("SurrealDB did not return subscription thumbnails")?;
        let rows: Vec<ThumbnailProjection> = serde_json::from_value(rows)
            .map_err(|error| format!("Invalid SurrealDB subscription thumbnails: {error}"))?;
        let mut best: HashMap<String, Option<String>> =
            rows.into_iter().map(|row| (row.subscription_id, row.item_id)).collect();
        Ok(ids.into_iter().map(|id| {
            let item = best.remove(&id).flatten();
            (id, item)
        }).collect())
    }

    /// Serve or create the cached thumbnail of one library item and persist its path on the
    /// item, like SQLite `library::ensure_thumbnail_path`. With `external_media` false (isolated
    /// copies and proofs) only files inside the profile are read, and ffmpeg never touches media
    /// outside it.
    pub fn desktop_ensure_thumbnail_path(
        &self, paths: &AppPaths, item_id: &str, external_media: bool,
    ) -> Result<Option<PathBuf>, String> {
        let item = self.desktop_get_library_item(item_id)?;
        let archive = library::archive_poster_path(paths, item_id);
        let archived = || library::valid_poster(&archive);
        let deleted = matches!(item.file_status.as_str(), "operator_deleted" | "delete_pending");
        if deleted && archived() {
            return Ok(Some(archive));
        }
        let readable = |path: &Path| if external_media {
            library::valid_poster(path)
        } else {
            localization_profile_file(paths, &path.to_string_lossy()).is_ok_and(|path| library::valid_poster(&path))
        };
        if let Some(existing) = item.thumbnail_path.as_deref().map(PathBuf::from).filter(|path| readable(path)) {
            return Ok(Some(existing));
        }
        let thumbnail_path = library::thumbnail_cache_path(paths, item_id);
        if readable(&thumbnail_path) {
            self.set_library_thumbnail_path(item_id, Some(&thumbnail_path))?;
            return Ok(Some(thumbnail_path));
        }
        if archived() {
            return Ok(Some(archive));
        }
        if deleted {
            return Ok(None);
        }
        let media_path = if external_media {
            library::resolve_media_path(paths, item.media_path.trim()).map_err(|error| error.to_string())?
        } else {
            // Media outside an isolated profile is never opened; its recorded thumbnail is kept.
            match localization_profile_file(paths, item.media_path.trim()) {
                Ok(path) => path,
                Err(_) => return Ok(None),
            }
        };
        if !media_path.is_file() {
            // The recorded thumbnail is forgotten only when the media is provably absent, never
            // because its share or drive did not answer.
            let absent = std::fs::metadata(&media_path).err()
                .is_some_and(|error| crate::media_probe::absence_confirmed(&media_path, &error, None));
            if absent && item.thumbnail_path.is_some() {
                self.set_library_thumbnail_path(item_id, None)?;
            }
            return Ok(None);
        }
        match crate::ffmpeg::generate_thumbnail(
            paths, &media_path, &thumbnail_path, library::thumbnail_timestamp_seconds(item.duration_ms),
        ) {
            Ok(()) if library::valid_poster(&thumbnail_path) => {
                self.set_library_thumbnail_path(item_id, Some(&thumbnail_path))?;
                library::request_thumbnail_cache_maintenance(paths);
                Ok(Some(thumbnail_path))
            }
            _ => {
                if thumbnail_path.exists() {
                    let _ = std::fs::remove_file(&thumbnail_path);
                }
                if item.thumbnail_path.is_some() {
                    self.set_library_thumbnail_path(item_id, None)?;
                }
                Ok(None)
            }
        }
    }

    fn set_library_thumbnail_path(&self, item_id: &str, thumbnail_path: Option<&Path>) -> Result<(), String> {
        let mut parameters = identifier_binding(item_id);
        parameters["path"] = json!(thumbnail_path.map(|path| text_bound(&path.to_string_lossy())));
        let _writer = self.lock_trial_work()?;
        self.query(SET_THUMBNAIL_PATH, parameters).map(|_| ())
    }

    fn video_library_by_id(&self, id: &str) -> Result<VideoLibraryRow, String> {
        self.desktop_video_libraries()?.into_iter().find(|row| row.id == id)
            .ok_or_else(|| "failed to load video library".to_string())
    }

    /// SQLite: `video_libraries::upsert_video_library`.
    pub fn desktop_upsert_video_library(&self, request: VideoLibraryUpsert) -> Result<VideoLibraryRow, String> {
        let name = video_libraries::normalize_library_name(request.name).map_err(|error| error.to_string())?;
        let root = video_libraries::normalize_library_root(request.root_path).map_err(|error| error.to_string())?;
        let id = request.id.as_deref().map(str::trim).filter(|value| !value.is_empty())
            .map(ToOwned::to_owned).unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut parameters = identifier_binding(&id);
        parameters["name_bound"] = json!(text_bound(&name));
        parameters["root_bound"] = json!(text_bound(&root.to_string_lossy()));
        parameters["set_active"] = json!(request.set_active);
        parameters["now"] = json!(now_ms());
        let results = {
            let _writer = self.lock_trial_work()?;
            self.query(UPSERT_VIDEO_LIBRARY, parameters)?
        };
        let outcome = results.iter().find(|row| row.get("video_library_upsert").is_some())
            .ok_or("SurrealDB did not return the saved video library")?;
        match outcome["conflict"].as_str() {
            Some("root_in_use") => return Err("another video library already uses this root folder".into()),
            Some(_) => return Err("more than one video library uses this root folder".into()),
            None => {}
        }
        let saved_id = outcome["saved_id"].as_str().ok_or("failed to load video library")?;
        self.video_library_by_id(saved_id)
    }

    /// SQLite: `video_libraries::set_active_video_library`.
    pub fn desktop_set_active_video_library(&self, id: &str) -> Result<VideoLibraryRow, String> {
        let results = {
            let _writer = self.lock_trial_work()?;
            self.query(SET_ACTIVE_VIDEO_LIBRARY, json!({"id_bound": text_bound(id)}))?
        };
        let state = results.iter().find_map(|row| row.get("video_library_state").and_then(Value::as_str))
            .ok_or("SurrealDB did not return the video library state")?;
        match state {
            "active" => self.video_library_by_id(id),
            "disabled" => Err(format!("video library is disabled: {id}")),
            _ => Err(format!("video library not found: {id}")),
        }
    }

    /// Removes only the `video_library` registry row; never touches media, subscriptions or
    /// library items. An active library may be removed (the active id moves to the most recently
    /// updated enabled library, as in SQLite `video_libraries::remove_video_library`); a library
    /// that subscriptions or library items still reference is refused.
    pub fn desktop_remove_video_library(&self, paths: &AppPaths, id: &str) -> Result<Vec<VideoLibraryRow>, String> {
        let default_root = video_libraries::default_video_library_root(paths).map_err(|error| error.to_string())?;
        let removal: VideoLibraryRemoval = {
            let _writer = self.lock_trial_work()?;
            projection(self.query(REMOVE_VIDEO_LIBRARY, json!({
                "id_bound": text_bound(id), "default_root": text_bound(&default_root.to_string_lossy()),
                "now": now_ms(),
            }))?, "video_library_removed", "the video library removal result")?
        };
        if !removal.video_library_removed {
            let items = if removal.items { " and by library items" } else { "" };
            return Err(format!(
                "Cannot remove this video library: it is still used by {} YouTube subscription(s){items}. \
                 Move them to another video library first. Nothing was changed and no files were touched.",
                removal.subscriptions,
            ));
        }
        self.desktop_video_libraries()
    }

    /// SQLite: `subscriptions::export_youtube_subscriptions_json` (same file format).
    pub fn desktop_export_youtube_subscriptions_json(
        &self, paths: &AppPaths, out_path: &Path,
    ) -> Result<YoutubeSubscriptionsExportSummary, String> {
        let rows = self.desktop_youtube_subscriptions(paths)?;
        let payload = YoutubeSubscriptionsExportFile {
            schema_version: subscriptions::EXPORT_SCHEMA_VERSION,
            exported_at_ms: now_ms(),
            app: "VoxVulgi".to_string(),
            subscriptions: export_entries(&rows),
        };
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let text = serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?;
        std::fs::write(out_path, format!("{text}\n")).map_err(|error| error.to_string())?;
        Ok(YoutubeSubscriptionsExportSummary {
            out_path: out_path.to_string_lossy().to_string(),
            count: payload.subscriptions.len(),
        })
    }

    /// SQLite: `subscriptions::export_subscriptions_snapshot` (timestamped backup in the
    /// configured export folder, pruned to the newest files, outcome recorded in the state file).
    pub fn desktop_export_subscriptions_snapshot(&self, paths: &AppPaths) -> Result<SubscriptionsExportReceipt, String> {
        let result = (|| -> Result<SubscriptionsExportReceipt, String> {
            let dir = paths.effective_subscriptions_export_dir().map_err(|error| error.to_string())?;
            std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            let filename = format!("subscriptions_{}.json", crate::jobs::format_yyyymmdd_hhmmss_utc(now_ms()));
            let final_path = dir.join(&filename);
            let temp_path = dir.join(format!(".{filename}.tmp-{}", Uuid::new_v4().simple()));
            let summary = match self.desktop_export_youtube_subscriptions_json(paths, &temp_path) {
                Ok(summary) => summary,
                Err(error) => {
                    let _ = std::fs::remove_file(&temp_path);
                    return Err(error);
                }
            };
            std::fs::rename(&temp_path, &final_path).map_err(|error| error.to_string())?;
            subscriptions::prune_subscriptions_export_dir(&dir).map_err(|error| error.to_string())?;
            Ok(SubscriptionsExportReceipt {
                path: final_path.to_string_lossy().to_string(),
                count: summary.count,
                providers: vec!["youtube".to_string()],
            })
        })();
        let mut state = subscriptions::read_subscriptions_export_state(paths);
        match &result {
            Ok(receipt) => {
                state.last_export_at_ms = Some(now_ms());
                state.last_export_path = Some(receipt.path.clone());
                state.last_export_count = Some(receipt.count as i64);
                state.last_error = None;
            }
            Err(error) => state.last_error = Some(error.clone()),
        }
        let _ = subscriptions::write_subscriptions_export_state(paths, &state);
        result
    }

    /// SQLite: `subscriptions::import_youtube_subscriptions_json`. Each entry is inserted, or
    /// merged into the subscription with exactly the same source URL; nothing is ever deleted
    /// except group memberships replaced by the entry's own list, as in the original.
    pub fn desktop_import_youtube_subscriptions_json(
        &self, in_path: &Path,
    ) -> Result<YoutubeSubscriptionsImportSummary, String> {
        let bytes = std::fs::read(in_path).map_err(|error| error.to_string())?;
        let payload: YoutubeSubscriptionsExportFile =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if !(subscriptions::MIN_SUPPORTED_EXPORT_SCHEMA_VERSION..=subscriptions::EXPORT_SCHEMA_VERSION)
            .contains(&payload.schema_version)
        {
            return Err(format!(
                "model/tool install failed: unsupported subscriptions export schema_version: {}",
                payload.schema_version
            ));
        }
        let statement = import_subscription_statement();
        let now = now_ms();
        let (mut inserted, mut updated) = (0_usize, 0_usize);
        for raw in &payload.subscriptions {
            let status = subscriptions::normalize_imported_source_status(&raw.source_status)
                .map_err(|error| error.to_string())?;
            let normalized = subscriptions::normalize_copied_upsert(YoutubeSubscriptionUpsert {
                id: None,
                title: raw.title.clone(),
                source_url: raw.source_url.clone(),
                folder_map: raw.folder_map.clone(),
                output_dir_override: raw.output_dir_override.clone(),
                library_id: None,
                use_browser_cookies: raw.use_browser_cookies,
                browser_cookie_source: raw.browser_cookie_source.clone(),
                auth_session_input: None,
                clear_auth_session: false,
                active: raw.active,
                preset_id: raw.preset_id.clone(),
                group_ids: raw.group_ids.clone(),
                refresh_interval_minutes: raw.refresh_interval_minutes,
            }).map_err(|error| error.to_string())?;
            let mut groups: Vec<String> = normalized.group_ids.iter().map(|group| text_bound(group)).collect();
            groups.sort_unstable();
            groups.dedup();
            let fields = json!({
                "title": text_bound(&normalized.title),
                "source_url": text_bound(&normalized.source_url),
                "folder_map": text_bound(&normalized.folder_map),
                "output_dir_override": normalized.output_dir_override.as_deref().map(text_bound),
                "use_browser_cookies": i64::from(normalized.use_browser_cookies),
                "browser_cookie_source": normalized.browser_cookie_source.as_deref().map(text_bound),
                "active": i64::from(normalized.active),
                "preset_id": normalized.preset_id.as_deref().map(|id| identifier_binding(id)["bound"].clone()),
                "refresh_interval_minutes": normalized.refresh_interval_minutes,
            });
            let _writer = self.lock_trial_work()?;
            let results = self.query(&statement, json!({
                "fields": fields, "status": status, "groups": groups,
                "new_id": Uuid::new_v4().to_string(), "now": now,
            }))?;
            let outcome = results.iter().find(|row| row.get("subscription_import").is_some())
                .ok_or("SurrealDB did not return the subscription import result")?;
            if outcome["ambiguous"] == true {
                return Err(format!(
                    "more than one subscription already uses this source URL: {}", normalized.source_url
                ));
            }
            if outcome["existed"] == true { updated += 1; } else { inserted += 1; }
        }
        Ok(YoutubeSubscriptionsImportSummary { total_in_file: payload.subscriptions.len(), inserted, updated })
    }

    /// SQLite: `subscriptions::youtube_subscription_videos`.
    pub fn desktop_youtube_subscription_videos(
        &self, subscription_id: &str, limit: usize,
    ) -> Result<YoutubeSubscriptionVideos, String> {
        let limit = limit.clamp(1, MAX_SUBSCRIPTION_VIDEOS_LIMIT);
        let mut parameters = identifier_binding(subscription_id);
        parameters["limit"] = json!(limit);
        parameters["needle"] = json!(text_bound(&format!("\"subscription_id\":\"{subscription_id}\"")));
        let SubscriptionVideosResult {
            known, mut downloaded, mut deleted, downloaded_contexts, deleted_contexts, pending,
        } = projection(self.query(&subscription_videos_statement(), parameters)?, "known", "the subscription videos")?;
        if !known {
            return Err(format!("model/tool install failed: subscription not found: {subscription_id}"));
        }
        apply_contexts(&mut downloaded, downloaded_contexts, false)?;
        apply_contexts(&mut deleted, deleted_contexts, false)?;
        let pending = subscriptions::parse_pending_subscription_video_rows(
            pending.into_iter().filter_map(|job| Some((job.target_title, job.params_json?))).collect(),
            subscription_id,
        );
        Ok(YoutubeSubscriptionVideos { downloaded, deleted, pending })
    }
}
