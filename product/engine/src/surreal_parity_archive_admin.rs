//! WP-0353 command parity (archive_admin): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_archive_admin.rs`.
//!
//! Every writer here holds the shared store writer lock from its first read to its commit, so the
//! worker claim/finish statements and the other library writers of this process cannot interleave.
//! None of these operations moves, copies or deletes a media file.

use std::collections::HashSet;
use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::library::{
    self, canonical_media_source, classify_direct_download_execution, DownloadLineageBackfillState, LibraryItem,
};
use crate::paths::AppPaths;
use crate::subscriptions::{self, ExistingDownloadsImportSummary};
use crate::surreal_desktop_jobs::exact_id_binding;
use crate::surreal_desktop_library::MEDIA_COLUMNS;
use crate::surreal_desktop_localization::bind_literal_text_fields;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::video_libraries::{
    VideoLibraryBundleFile, VideoLibraryBundleSummary, VIDEO_LIBRARY_BUNDLE_SCHEMA_VERSION,
};
use crate::EngineError;

// Round 2 (archive_subscriptions): YouTube archive seeding, imported memberships, queue identity
// compaction and the subscription projections.
mod archive_members;
mod association_keys;
mod projections;
mod queue_reconcile;

const LIBRARY_SCAN_PAGE: usize = 4_000;
const MEDIA_PATH_SCAN_PAGE: usize = 10_000;
const MAX_DOWNLOAD_LINEAGE_BACKFILL_BATCH: usize = 500;

/// SQLite cascaded `localization_preview_active -> localization_preview_publication` with RESTRICT
/// and immutability triggers; that outcome is not reproducible here, so such a record is refused.
const REMOVE_RECORD_GUARD: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $publications = SELECT VALUE id FROM localization_preview_publication WHERE item_id = $item_id LIMIT 1;
LET $active_previews = SELECT VALUE id FROM localization_preview_active WHERE item_id = $item_id LIMIT 1;
RETURN { preview_owned: array::len($publications) > 0 OR array::len($active_previews) > 0 };
"#;

/// The SQLite `DELETE FROM library_item` plus its `ON DELETE CASCADE` / `SET NULL` children.
const REMOVE_RECORD: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $item = type::record('library_item', $item_id);
LET $publications = SELECT VALUE id FROM localization_preview_publication WHERE item_id = $item_id LIMIT 1;
LET $active_previews = SELECT VALUE id FROM localization_preview_active WHERE item_id = $item_id LIMIT 1;
IF array::len($publications) > 0 OR array::len($active_previews) > 0 {
    THROW 'library record owns localization preview publications';
};
-- A removed record stays removed: its media is not downloaded again until it is allowed again.
LET $identities = SELECT service, media_id, canonical_url FROM media_source_identity
    WITH INDEX idx_vv_source_identity_library_item WHERE library_item_id = $item_id;
LET $removed_media = array::concat($identities, IF $source = NULL { [] } ELSE { [{
    service: $source.service, media_id: string::slice($source.media, 1), canonical_url: string::slice($source.url, 1)
}] });
FOR $media IN $removed_media {
    LET $active = SELECT VALUE vv_id FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion
        WHERE service = $media.service AND media_id = $media.media_id AND (restored_at_ms = NONE OR restored_at_ms = NULL) LIMIT 1;
    -- Another record of the same media keeps it: only this duplicate goes.
    LET $owner = type::record('media_source_identity', string::concat($media.service, '__', $media.media_id)).library_item_id ?? NULL;
    LET $linked = IF $owner != NULL AND $owner != $item_id AND type::record('library_item', $owner).vv_id != NONE { $owner } ELSE { NULL };
    LET $same = IF $linked != NULL { [$linked] } ELSE {
        SELECT VALUE vv_id FROM library_item WITH INDEX idx_vv_library_uri
            WHERE source_uri = $media.canonical_url AND vv_id != $item_id LIMIT 1
    };
    IF array::len($same) > 0 {
        UPDATE type::record('media_source_identity', string::concat($media.service, '__', $media.media_id))
            SET library_item_id = $same[0], updated_at_ms = $now WHERE library_item_id = $item_id RETURN NONE;
    };
    IF array::len($same) = 0 AND array::len($active) = 0 AND ($item.vv_id ?? NONE) != NONE {
        LET $member = SELECT source_subscription_id, source_title_snapshot FROM media_source_membership
            WITH INDEX idx_vv_search_membership_media
            WHERE media_id = $media.media_id AND service = $media.service LIMIT 1;
        LET $previous = SELECT VALUE vv_id FROM playlist_exclusion ORDER BY vv_id DESC LIMIT 1;
        LET $event_id = ($previous[0] ?? 0) + 1;
        CREATE type::record('playlist_exclusion', <string> $event_id) SET vv_id = $event_id, service = $media.service,
            media_id = $media.media_id, source_url = $media.canonical_url, title = $item.title,
            removed_from_subscription_id = $member[0].source_subscription_id ?? NULL,
            removed_from_title = $member[0].source_title_snapshot ?? NULL, removed_at_ms = $now,
            removal_kind = 'library_record' RETURN NONE;
    };
};
UPDATE media_source_identity SET library_item_id = NULL, repair_state = 'record_removed', updated_at_ms = $now
    WHERE library_item_id = $item_id RETURN NONE;
DELETE type::record('ingest_provenance', $item_id) RETURN NONE;
DELETE type::record('library_download_lineage', $item_id) RETURN NONE;
DELETE library_item_tag WHERE item_id = $item_id RETURN NONE;
DELETE library_item_smart_tag WHERE item_id = $item_id RETURN NONE;
DELETE subtitle_track WHERE item_id = $item_id RETURN NONE;
DELETE item_speaker WHERE item_id = $item_id RETURN NONE;
DELETE item_voice_plan WHERE item_id = $item_id RETURN NONE;
DELETE localization_workspace_item WHERE item_id = $item_id RETURN NONE;
DELETE media_import_evidence WHERE library_item_id = $item_id RETURN NONE;
LET $removed = DELETE $item RETURN BEFORE;
RETURN { removed: array::len($removed) > 0 };
COMMIT TRANSACTION;
"#;

const ITEM_MEDIA_PATH: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
RETURN { media_path: type::record('library_item', $item_id).media_path ?? NULL };
"#;

/// Keeps the migrated `youtube_video_candidate` flag true to the SQLite update trigger; rows the
/// SurrealDB build created carry no flag and are classified at read time.
const RELOCATE_MEDIA: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $item = type::record('library_item', $item_id);
LET $previous = string::slice($literal_previous_path, 1);
LET $new_path = string::slice($literal_new_path, 1);
IF $item.vv_id = NONE OR $item.media_path != $previous { THROW 'library path changed; relocation refused'; };
UPDATE $item SET media_path = $new_path, youtube_video_candidate = IF youtube_video_candidate = NONE { NONE }
    ELSE IF (string::matches(source_uri ?? '', '(?i-u:youtube[.]com|youtu[.]be)')
            OR string::matches(source_type ?? '', '(?i-u:youtube)'))
        AND ((width != NONE AND width != NULL) OR (height != NONE AND height != NULL)
            OR (video_codec != NONE AND video_codec != NULL)
            OR string::matches($new_path, '(?i-u:[.](mp4|mkv|webm|mov))$')) { 1 } ELSE { 0 }
    RETURN NONE;
LET $old_observations = SELECT VALUE id FROM media_availability_observation WHERE path = $previous;
LET $new_observations = SELECT VALUE id FROM media_availability_observation WHERE path = $new_path;
UPDATE $old_observations SET invalidated_at_ms = $now, next_refresh_at_ms = 0 RETURN NONE;
IF array::len($old_observations) = 0 {
    CREATE type::record('media_availability_observation', crypto::sha256(encoding::json::encode([['str', $previous]])))
        SET path = $previous, state = 'unreachable', observed_at_ms = 0, source = 'invalidated',
            duration_ms = 0, next_refresh_at_ms = 0, invalidated_at_ms = $now RETURN NONE;
};
IF $invalidate_new_path {
    UPDATE $new_observations SET invalidated_at_ms = $now, next_refresh_at_ms = 0 RETURN NONE;
    IF array::len($new_observations) = 0 {
        CREATE type::record('media_availability_observation', crypto::sha256(encoding::json::encode([['str', $new_path]])))
            SET path = $new_path, state = 'unreachable', observed_at_ms = 0, source = 'invalidated',
                duration_ms = 0, next_refresh_at_ms = 0, invalidated_at_ms = $now RETURN NONE;
    };
};
UPDATE media_source_identity SET repair_state = 'ready', last_error = NULL, updated_at_ms = $now
    WHERE library_item_id = $item_id RETURN NONE;
RETURN { relocated: true };
COMMIT TRANSACTION;
"#;

/// The SQLite raw-50 legacy candidate list: exact URL or ASCII-case-insensitive media-id match,
/// newest first. Only read while the identity has no linked library item.
const SOURCE_IDENTITY_SNAPSHOT: &str = r#"
BEGIN READ ONLY;
LET $service = string::slice($literal_service, 1);
LET $media_id = string::slice($literal_media_id, 1);
LET $new_url = string::slice($literal_new_url, 1);
LET $identity = type::record('media_source_identity', string::concat($service, '__', $media_id));
LET $linked = $identity.library_item_id;
LET $candidates = IF $linked = NONE OR $linked = NULL {
    SELECT <string> vv_id AS id, source_uri, created_at_ms, vv_sqlite_rowid ?? 9223372036854775807 AS rowid_order
        FROM library_item WHERE source_uri = $new_url OR string::matches(source_uri, string::slice($literal_pattern, 1))
        ORDER BY created_at_ms DESC, rowid_order DESC, id DESC LIMIT 50
} ELSE { [] };
RETURN { linked: IF $linked = NONE OR $linked = NULL { NULL } ELSE { <string> $linked }, candidates: $candidates };
COMMIT;
"#;

const REPLACE_SOURCE_URL: &str = r#"
BEGIN TRANSACTION;
LET $service = string::slice($literal_service, 1);
LET $media_id = string::slice($literal_media_id, 1);
LET $new_url = string::slice($literal_new_url, 1);
LET $canonical_url = string::slice($literal_canonical_url, 1);
LET $identity = type::record('media_source_identity', string::concat($service, '__', $media_id));
LET $linked = $identity.library_item_id;
LET $current_link = IF $linked = NONE OR $linked = NULL { NULL } ELSE { <string> $linked };
IF $current_link != (IF $literal_expected_link = NULL { NULL } ELSE { string::slice($literal_expected_link, 1) }) {
    THROW 'library_source_candidates_changed';
};
LET $candidate = IF $candidate_bound = NULL { NULL } ELSE IF $candidate_uuid { $candidate_bound }
    ELSE { string::slice($candidate_bound, 1) };
IF $candidate != NULL AND type::record('library_item', $candidate).source_uri != string::slice($literal_candidate_uri, 1) {
    THROW 'library_source_candidates_changed';
};
IF $identity.service = NONE {
    CREATE $identity SET service = $service, media_id = $media_id, canonical_url = $canonical_url,
        repair_state = 'ready', created_at_ms = $now, updated_at_ms = $now RETURN NONE;
} ELSE {
    UPDATE $identity SET canonical_url = $canonical_url RETURN NONE;
};
LET $alias = type::record('media_source_alias', string::concat($service, '__', $media_id, '__', $new_url));
IF $alias.service = NONE {
    CREATE $alias SET service = $service, media_id = $media_id, source_url = $new_url, created_at_ms = $now RETURN NONE;
};
IF $candidate != NULL {
    UPDATE $identity SET library_item_id = $candidate, repair_state = 'ready', updated_at_ms = $now
        WHERE library_item_id = NONE OR library_item_id = NULL RETURN NONE;
};
UPDATE $identity SET canonical_url = $new_url, last_failed_url = NULL, last_error = NULL,
    repair_state = IF library_item_id = NONE OR library_item_id = NULL { 'ready' } ELSE { 'missing' },
    updated_at_ms = $now RETURN NONE;
RETURN { replaced: true };
COMMIT TRANSACTION;
"#;

/// Primary-key range pages: a full pass over 163k rows takes about a second and never sorts.
const MEDIA_PATH_PAGE: &str =
    "SELECT id AS cursor, media_path FROM library_item WHERE $cursor = NULL OR id > $cursor LIMIT $limit;";

/// Same row shape as the SurrealDB local import (`PUBLISH_LOCAL_IMPORT`) and the SQLite
/// `insert_library_item`: default library, `local_import` origin, available file.
const INDEX_LOCAL_FILE: &str = r#"
BEGIN TRANSACTION;
LET $decoded = object::from_entries(object::entries($new_item).map(|$field| [
    $field[0], IF type::is_string($field[1]) {
        IF string::starts_with($field[1], '~') { string::slice($field[1], 1) } ELSE { $field[1] }
    } ELSE { $field[1] }
]));
LET $item = type::record('library_item', $item_id);
IF $item.vv_id != NONE { THROW 'library item already exists'; };
LET $default_library = (SELECT VALUE vv_id FROM video_library WHERE kind = 'default' LIMIT 1)[0];
CREATE $item CONTENT object::extend($decoded, {
    library_id: $default_library, origin: 'local_import', file_status: 'available'
}) RETURN NONE;
RETURN { imported: true };
COMMIT TRANSACTION;
"#;

const LINEAGE_CURSOR: &str =
    "RETURN { cursor_text: meta:library_download_lineage_backfill_v1_last_job_rowid.value ?? NULL, has_cursor: true };";

const LINEAGE_CANDIDATES: &str = r#"
BEGIN READ ONLY;
LET $candidates = SELECT <string> vv_id AS job_id, vv_sqlite_rowid AS rowid, <string> item_id AS item_id,
        IF batch_id = NONE OR batch_id = NULL { NULL } ELSE { <string> batch_id } AS batch_id, params_json,
        type::record('library_item', item_id).created_at_ms AS item_created_at_ms
    FROM job WHERE type = 'download_direct_url' AND status = 'succeeded' AND vv_sqlite_rowid > $cursor
        AND item_id != NONE AND item_id != NULL AND type::record('library_item', item_id).vv_id != NONE
    ORDER BY rowid ASC LIMIT $limit;
RETURN { candidates: $candidates };
COMMIT;
"#;

/// Lineage rows and the resume cursor commit together, like the SQLite step.
const RECORD_LINEAGE: &str = r#"
BEGIN TRANSACTION;
LET $decode = |$binding| IF $binding = NULL { NULL } ELSE IF $binding.uuid_reference { $binding.bound }
    ELSE { string::slice($binding.bound, 1) };
LET $stored_cursor = meta:library_download_lineage_backfill_v1_last_job_rowid.value ?? NULL;
IF $stored_cursor != (IF $literal_expected_cursor = NULL { NULL } ELSE { string::slice($literal_expected_cursor, 1) }) {
    THROW 'download lineage backfill cursor changed';
};
FOR $row IN $rows {
    LET $job_id = $decode($row.job);
    LET $item_id = $decode($row.item);
    LET $job = type::record('job', $job_id);
    IF $job.vv_id = NONE OR $job.item_id != $item_id { THROW 'direct-download source job changed'; };
    LET $lineage = type::record('library_download_lineage', $item_id);
    IF $lineage.item_id = NONE {
        CREATE $lineage SET item_id = $item_id, source_job_id = $job_id,
            source_batch_id = $decode($row.batch) ?? ($job.batch_id ?? NULL),
            source_subscription_id = $decode($row.subscription),
            service = $row.service, origin_kind = $row.origin_kind, work_track = $row.work_track,
            item_created_at_ms = $row.item_created_at_ms, recorded_at_ms = $now RETURN NONE;
    };
};
IF $next_cursor != NULL {
    UPSERT meta:library_download_lineage_backfill_v1_last_job_rowid
        SET key = 'library_download_lineage_backfill_v1_last_job_rowid', value = <string> $next_cursor RETURN NONE;
};
RETURN { recorded: true };
COMMIT TRANSACTION;
"#;

const LINEAGE_REMAINING: &str = r#"
BEGIN READ ONLY;
LET $items = SELECT VALUE item_id FROM job
    WHERE type = 'download_direct_url' AND status = 'succeeded' AND vv_sqlite_rowid > $cursor
        AND item_id != NONE AND item_id != NULL;
LET $remaining = array::len($items.filter(|$id| type::record('library_item', $id).vv_id != NONE
    AND type::record('library_download_lineage', $id).item_id = NONE));
RETURN { remaining: $remaining };
COMMIT;
"#;

#[derive(Deserialize)]
struct SourceSnapshot {
    linked: Option<String>,
    candidates: Vec<SourceCandidate>,
}

#[derive(Deserialize)]
struct SourceCandidate {
    id: String,
    source_uri: String,
}

#[derive(Deserialize)]
struct MediaPathRow {
    cursor: String,
    media_path: Option<String>,
}

#[derive(Deserialize)]
struct PagedItem {
    cursor: String,
    #[serde(flatten)]
    item: LibraryItem,
}

#[derive(Deserialize)]
struct LineageCandidate {
    job_id: String,
    rowid: i64,
    item_id: String,
    batch_id: Option<String>,
    params_json: String,
    item_created_at_ms: i64,
}

#[derive(Deserialize)]
struct StoredDownloadParams {
    url: String,
    #[serde(default)]
    subscription_id: Option<String>,
}

fn refused(message: impl Into<String>) -> String {
    EngineError::InstallFailed(message.into()).to_string()
}

fn io_failed(error: std::io::Error) -> String {
    EngineError::from(error).to_string()
}

/// The statement result that carries `field` (transaction markers return unrelated values).
fn projection<T: serde::de::DeserializeOwned>(results: Vec<Value>, field: &str) -> Result<T, String> {
    let value = results.into_iter().find(|row| row.get(field).is_some())
        .ok_or("SurrealDB did not return the requested library result")?;
    serde_json::from_value(value).map_err(|error| format!("Invalid SurrealDB library result: {error}"))
}

fn rows<T: serde::de::DeserializeOwned>(results: Vec<Value>) -> Result<Vec<T>, String> {
    let value = results.into_iter().next().ok_or("SurrealDB did not return library rows")?;
    serde_json::from_value(value).map_err(|error| format!("Invalid SurrealDB library rows: {error}"))
}

fn id_binding(id: &str) -> Value {
    let (bound, uuid_reference) = exact_id_binding(id);
    json!({"bound": bound, "uuid_reference": uuid_reference})
}

impl SurrealTrial {
    /// Removes one library metadata record and the rows SQLite cascaded from it. No file is touched.
    pub fn desktop_remove_canonical_library_record(&self, item_id: &str) -> Result<bool, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Ok(false);
        }
        let (bound, uuid_reference) = exact_id_binding(item_id);
        let saved = self.query(
            "LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
             RETURN { source_uri: type::record('library_item', $item_id).source_uri ?? NULL };",
            json!({"bound": bound, "uuid_reference": uuid_reference}),
        )?;
        let source = saved.last().and_then(|row| row["source_uri"].as_str())
            .and_then(crate::library::canonical_media_source)
            .map(|source| json!({
                "service": source.service, "media": format!("~{}", source.media_id), "url": format!("~{}", source.canonical_url),
            }));
        let params = json!({"bound": bound, "uuid_reference": uuid_reference, "source": source, "now": now_ms()});
        let _writer = self.lock_trial_work()?;
        let guard: Value = projection(self.query(REMOVE_RECORD_GUARD, params.clone())?, "preview_owned")?;
        if guard["preview_owned"] != false {
            return Err(refused(
                "this library record owns localization preview publications; it was not removed",
            ));
        }
        let outcome: Value = projection(self.query(REMOVE_RECORD, params)?, "removed")?;
        outcome["removed"].as_bool().ok_or_else(|| "SurrealDB did not confirm the record removal".into())
    }

    /// Points one library record at an existing file. The file itself is only read (canonicalized).
    pub fn desktop_relocate_canonical_media(&self, item_id: &str, new_path: &Path) -> Result<LibraryItem, String> {
        let canonical = new_path.canonicalize().map_err(io_failed)?;
        if !canonical.is_file() {
            return Err(refused("the selected relocation target is not a file"));
        }
        let canonical_text = canonical.to_string_lossy().to_string();
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err(refused("library item not found"));
        }
        let (bound, uuid_reference) = exact_id_binding(item_id);
        let previous_path = {
            let _writer = self.lock_trial_work()?;
            let current: Value = projection(self.query(ITEM_MEDIA_PATH, json!({
                "bound": bound, "uuid_reference": uuid_reference,
            }))?, "media_path")?;
            let previous_path = current["media_path"].as_str()
                .ok_or_else(|| refused("library item not found"))?.to_owned();
            let outcome: Value = projection(self.query(RELOCATE_MEDIA, json!({
                "bound": bound, "uuid_reference": uuid_reference,
                "literal_previous_path": format!("~{previous_path}"),
                "literal_new_path": format!("~{canonical_text}"),
                "invalidate_new_path": !previous_path.eq_ignore_ascii_case(&canonical_text),
                "now": now_ms(),
            }))?, "relocated")?;
            if outcome["relocated"] != true {
                return Err("SurrealDB did not confirm the relocation".into());
            }
            previous_path
        };
        library::invalidate_media_path_observation_rewrite_memory(&previous_path, &canonical_text);
        self.desktop_get_library_item(item_id)
    }

    /// Accepts a replacement link only when it names the same canonical video, then relinks a legacy
    /// library item by source URL exactly like the SQLite source-identity preparation.
    pub fn desktop_replace_canonical_source_url(
        &self, service: &str, media_id: &str, new_url: &str,
    ) -> Result<(), String> {
        let replacement = canonical_media_source(new_url)
            .ok_or_else(|| refused("replacement URL is invalid"))?;
        if replacement.service != service || replacement.media_id != media_id {
            return Err(refused("replacement URL points to a different source video"));
        }
        let new_url = new_url.trim();
        let identity = json!({
            "literal_service": format!("~{}", replacement.service),
            "literal_media_id": format!("~{}", replacement.media_id),
            "literal_new_url": format!("~{new_url}"),
        });
        let _writer = self.lock_trial_work()?;
        let mut read = identity.clone();
        read["literal_pattern"] = json!(format!("~(?i-u:{})", regex::escape(&replacement.media_id)));
        let snapshot: SourceSnapshot = projection(self.query(SOURCE_IDENTITY_SNAPSHOT, read)?, "candidates")?;
        let candidate = snapshot.candidates.iter().find(|row| {
            canonical_media_source(&row.source_uri).is_some_and(|source| {
                source.service == replacement.service && source.media_id == replacement.media_id
            })
        });
        let (candidate_bound, candidate_uuid) = candidate.map(|row| exact_id_binding(&row.id))
            .map_or((Value::Null, false), |(bound, uuid)| (Value::String(bound), uuid));
        let mut write = identity;
        write["literal_canonical_url"] = json!(format!("~{}", replacement.canonical_url));
        write["literal_expected_link"] = json!(snapshot.linked.as_ref().map(|id| format!("~{id}")));
        write["candidate_bound"] = candidate_bound;
        write["candidate_uuid"] = json!(candidate_uuid);
        write["literal_candidate_uri"] = json!(format!("~{}", candidate.map_or("", |row| row.source_uri.as_str())));
        write["now"] = json!(now_ms());
        let outcome: Value = projection(self.query(REPLACE_SOURCE_URL, write)?, "replaced")?;
        if outcome["replaced"] != true {
            return Err("SurrealDB did not confirm the source replacement".into());
        }
        Ok(())
    }

    fn archive_admin_media_paths(&self) -> Result<HashSet<String>, String> {
        let mut paths = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<MediaPathRow> = rows(self.query(
                MEDIA_PATH_PAGE, json!({"cursor": cursor, "limit": MEDIA_PATH_SCAN_PAGE}),
            )?)?;
            let complete = page.len() < MEDIA_PATH_SCAN_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            paths.extend(page.into_iter().filter_map(|row| row.media_path));
            if complete || cursor.is_none() {
                return Ok(paths);
            }
        }
    }

    fn archive_admin_index_local_file(&self, paths: &AppPaths, input: &Path) -> Result<(), String> {
        let input = input.canonicalize().map_err(io_failed)?;
        let source_uri = input.to_string_lossy().to_string();
        let item = library::prepare_media_item(paths, &input, "local_file", &source_uri, None)
            .map_err(|error| error.to_string())?;
        let mut row = json!({
            "vv_id": item.id, "created_at_ms": item.created_at_ms, "source_type": item.source_type,
            "source_uri": item.source_uri, "title": item.title, "media_path": item.media_path,
            "duration_ms": item.duration_ms, "width": item.width, "height": item.height,
            "container": item.container, "video_codec": item.video_codec, "audio_codec": item.audio_codec,
            "thumbnail_path": item.thumbnail_path,
        });
        bind_literal_text_fields(&mut row)?;
        let _writer = self.lock_trial_work()?;
        let outcome: Value = projection(
            self.query(INDEX_LOCAL_FILE, json!({"new_item": row, "item_id": item.id}))?, "imported",
        )?;
        if outcome["imported"] != true {
            return Err("SurrealDB did not confirm the imported library item".into());
        }
        Ok(())
    }

    /// Adds a library record for every media file under `scan_dir` whose exact canonical path is not
    /// in the library yet. Index only: files are probed for metadata and never moved or changed.
    pub fn desktop_import_existing_downloads_index_only(
        &self, paths: &AppPaths, scan_dir: &Path, max_depth: Option<usize>, max_files: Option<usize>,
    ) -> Result<ExistingDownloadsImportSummary, String> {
        let scan_dir = scan_dir.canonicalize().unwrap_or_else(|_| scan_dir.to_path_buf());
        if !scan_dir.exists() || !scan_dir.is_dir() {
            return Err(refused(format!("scan folder not found: {}", scan_dir.to_string_lossy())));
        }
        let max_depth = subscriptions::normalize_legacy_scan_limit(
            max_depth, subscriptions::DEFAULT_LEGACY_IMPORT_MAX_DEPTH, subscriptions::MAX_LEGACY_ANALYSIS_MAX_DEPTH,
        );
        let max_files = subscriptions::normalize_legacy_scan_limit(
            max_files, subscriptions::DEFAULT_LEGACY_IMPORT_MAX_FILES, subscriptions::MAX_LEGACY_ANALYSIS_MAX_FILES,
        );
        let media_files = subscriptions::collect_media_files(&scan_dir, max_depth, max_files);
        let mut existing_paths = self.archive_admin_media_paths()?;
        let mut imported_items = 0_usize;
        let mut skipped_existing_items = 0_usize;
        let mut failures = 0_usize;
        for file in &media_files {
            let canonical = file.canonicalize().unwrap_or_else(|_| file.clone());
            let media_path = canonical.to_string_lossy().to_string();
            if existing_paths.contains(&media_path) {
                skipped_existing_items += 1;
                continue;
            }
            match self.archive_admin_index_local_file(paths, &canonical) {
                Ok(()) => {
                    imported_items += 1;
                    existing_paths.insert(media_path);
                }
                Err(_) => failures += 1,
            }
        }
        Ok(ExistingDownloadsImportSummary {
            scanned_dir: scan_dir.to_string_lossy().to_string(),
            discovered_media_files: media_files.len(),
            imported_items,
            skipped_existing_items,
            failures,
        })
    }

    fn archive_admin_items_under_roots(&self, roots: &[String]) -> Result<Vec<LibraryItem>, String> {
        if roots.is_empty() {
            return Ok(Vec::new());
        }
        let statement = format!(
            "SELECT id AS cursor, {MEDIA_COLUMNS} FROM library_item \
             WHERE ($cursor = NULL OR id > $cursor) AND vv_id != NONE LIMIT $limit;"
        );
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<PagedItem> = rows(self.query(
                &statement, json!({"cursor": cursor, "limit": LIBRARY_SCAN_PAGE}),
            )?)?;
            let complete = page.len() < LIBRARY_SCAN_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            items.extend(page.into_iter().map(|row| row.item).filter(|item| {
                roots.iter().any(|root| library::path_is_under_root(&item.media_path, root))
            }));
            if complete || cursor.is_none() {
                break;
            }
        }
        items.sort_by(|left, right| {
            right.created_at_ms.cmp(&left.created_at_ms).then_with(|| left.id.cmp(&right.id))
        });
        Ok(items)
    }

    /// Writes the libraries, YouTube subscriptions and library records under the library roots to
    /// the operator-chosen JSON file. Read-only for the store.
    pub fn desktop_export_video_library_bundle(
        &self, paths: &AppPaths, out_path: &Path,
    ) -> Result<VideoLibraryBundleSummary, String> {
        let libraries = self.desktop_video_libraries()?;
        let active_video_library_id = libraries.iter().find(|library| library.selected)
            .map(|library| library.id.clone());
        let roots: Vec<String> = libraries.iter().map(|library| library.root_path.clone()).collect();
        let youtube_subscriptions = self.desktop_youtube_subscriptions(paths)?;
        let library_items = self.archive_admin_items_under_roots(&roots)?;
        let bundle = VideoLibraryBundleFile {
            schema_version: VIDEO_LIBRARY_BUNDLE_SCHEMA_VERSION,
            exported_at_ms: now_ms(),
            app: "VoxVulgi".to_string(),
            active_video_library_id,
            libraries,
            youtube_subscriptions,
            library_items,
        };
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(io_failed)?;
        }
        let text = serde_json::to_string_pretty(&bundle).map_err(|error| EngineError::from(error).to_string())?;
        std::fs::write(out_path, format!("{text}\n")).map_err(io_failed)?;
        Ok(VideoLibraryBundleSummary {
            path: out_path.to_string_lossy().to_string(),
            libraries: bundle.libraries.len(),
            youtube_subscriptions: bundle.youtube_subscriptions.len(),
            library_items: bundle.library_items.len(),
        })
    }

    fn archive_admin_lineage_cursor(&self) -> Result<(Option<String>, i64), String> {
        let stored: Value = projection(self.query(LINEAGE_CURSOR, json!({}))?, "has_cursor")?;
        let text = stored["cursor_text"].as_str().map(str::to_owned);
        let cursor = text.as_deref().and_then(|value| value.parse::<i64>().ok()).unwrap_or(0).max(0);
        Ok((text, cursor))
    }

    /// One bounded step of the legacy download-lineage backfill over migrated job rows. Jobs created
    /// by the SurrealDB build have no SQLite row number; their lineage is written when they finish.
    pub fn desktop_backfill_download_lineage_batch(
        &self, requested_limit: usize,
    ) -> Result<DownloadLineageBackfillState, String> {
        self.desktop_backfill_download_lineage_step(requested_limit, true)?.state
            .ok_or_else(|| "SurrealDB did not count the remaining download lineage work".into())
    }

    /// The step, for a caller that repeats it. `exact` counts what remains after every step, as
    /// the command does. Without it the count is skipped while a step still found a full page of
    /// jobs: that count reads every remaining job and two records for each, which at 250,000 jobs
    /// costs several seconds per step and is only needed to recognise the end.
    ///
    /// The writer lock is held for the write only. The reads before and after it are plain
    /// reads, and the write itself refuses a cursor that another caller moved in between.
    pub(crate) fn desktop_backfill_download_lineage_step(
        &self, requested_limit: usize, exact: bool,
    ) -> Result<DownloadLineageBackfillStep, String> {
        let limit = requested_limit.clamp(1, MAX_DOWNLOAD_LINEAGE_BACKFILL_BATCH);
        let (cursor_text, cursor) = self.archive_admin_lineage_cursor()?;
        let candidates: Value = projection(
            self.query(LINEAGE_CANDIDATES, json!({"cursor": cursor, "limit": limit}))?, "candidates",
        )?;
        let candidates: Vec<LineageCandidate> = serde_json::from_value(candidates["candidates"].clone())
            .map_err(|error| format!("Invalid SurrealDB lineage candidates: {error}"))?;
        let candidate_count = candidates.len();
        let mut advanced_cursor = cursor;
        let mut lineage_rows = Vec::new();
        for candidate in candidates {
            advanced_cursor = candidate.rowid;
            let Ok(parsed) = serde_json::from_str::<StoredDownloadParams>(&candidate.params_json) else {
                continue;
            };
            let Some(classification) =
                classify_direct_download_execution(&parsed.url, parsed.subscription_id.as_deref())
            else {
                continue;
            };
            lineage_rows.push(json!({
                "job": id_binding(&candidate.job_id), "item": id_binding(&candidate.item_id),
                "batch": candidate.batch_id.as_deref().map(id_binding),
                "subscription": parsed.subscription_id.as_deref().map(id_binding),
                "service": classification.service, "origin_kind": classification.origin_kind,
                "work_track": classification.work_track, "item_created_at_ms": candidate.item_created_at_ms,
            }));
        }
        let recorded_rows = lineage_rows.len();
        let outcome: Value = {
            let _writer = self.lock_trial_work()?;
            projection(self.query(RECORD_LINEAGE, json!({
                "rows": lineage_rows,
                "literal_expected_cursor": cursor_text.as_ref().map(|text| format!("~{text}")),
                "next_cursor": (advanced_cursor != cursor).then_some(advanced_cursor),
                "now": now_ms(),
            }))?, "recorded")?
        };
        if outcome["recorded"] != true {
            return Err("SurrealDB did not confirm the download lineage step".into());
        }
        let (_, cursor_job_rowid) = self.archive_admin_lineage_cursor()?;
        // A full page proves more jobs follow; only a short page can be the last one.
        let state = if exact || candidate_count < limit {
            let remaining: Value = projection(
                self.query(LINEAGE_REMAINING, json!({"cursor": cursor_job_rowid}))?, "remaining",
            )?;
            let remaining_candidates = remaining["remaining"].as_u64()
                .ok_or("Invalid SurrealDB lineage backfill count")? as usize;
            Some(DownloadLineageBackfillState {
                complete: remaining_candidates == 0,
                has_more: remaining_candidates > 0,
                cursor_job_rowid,
                remaining_candidates,
            })
        } else {
            None
        };
        Ok(DownloadLineageBackfillStep { cursor_job_rowid, candidate_count, recorded_rows, state })
    }
}

/// What one backfill step did. `state` is the counted state; it is absent when the step found a
/// full page and its caller did not ask for the count.
pub(crate) struct DownloadLineageBackfillStep {
    pub(crate) cursor_job_rowid: i64,
    pub(crate) candidate_count: usize,
    pub(crate) recorded_rows: usize,
    pub(crate) state: Option<DownloadLineageBackfillState>,
}
