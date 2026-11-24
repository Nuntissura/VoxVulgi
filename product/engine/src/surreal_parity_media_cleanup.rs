//! WP-0353 command parity (media_cleanup): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_media_cleanup.rs`.
//!
//! Ports every stage of `media_cleanup.rs`: inventory, reconciliation preview and apply, hashing,
//! decisions, quarantine and rollback. The mutating stages keep the original's journal order:
//! each SQLite write transaction is one SurrealDB transaction taken under `SurrealTrial.writes`
//! (the lock every job claim takes), it re-proves the paused-queue/zero-running-jobs boundary
//! first, and it returns a verdict that maps to the original's refusal text. Files are only read
//! or moved outside the lock, exactly where the original moved them.
//!
//! Rows follow the migrated layout: the record key is the hash of the SQLite primary key
//! (`localization_record_key`), text is stored as text and an `*_id` field holding a canonical
//! UUID is stored as a UUID (`bind_literal_text_fields` plus the `$decode` step below).
//!
//! One request to the store is limited to a few megabytes, so a publication that can be larger
//! than that (an inventory step, the reconciliation evidence, the duplicate groups) is first
//! written in chunks to `trial_media_cleanup_stage` and then applied by a single transaction
//! that also proves every chunk is present. Chunks are never read by anything else.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::media_cleanup::{
    files_have_identical_bytes, is_media_file, media_filename_key, modified_ms, move_verified,
    native_file_identity, normalize_path_key, parse_cleanup_relink_journal, path_identity_keys,
    path_within_roots, paths_equivalent_with_aliases, paths_overlap, stable_cleanup_candidate_id,
    stable_variant_id, staged_hashes_with_snapshot_cache, verify_path, youtube_id_from_media_filename,
    CleanupFileRow, CleanupIdentityRelinkJournal, CleanupLibraryPathJournal, CleanupRelinkJournal,
    MediaCleanupAdvanceSummary, MediaCleanupApplySummary, MediaCleanupGroup, MediaCleanupGroupMember,
    MediaCleanupReconciliationCandidate, MediaCleanupReconciliationSummary, MediaCleanupRun,
    MediaCleanupVariant,
};
use crate::paths::AppPaths;
use crate::surreal_desktop_localization::{
    bind_literal_text_fields, identifier_binding, localization_record_key, profile_root,
    self_contained_profile, strip_profile_prefix,
};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::{library, root_rebind, EngineError};

/// Whole-table projections (library items, one run's inventory) exceed the default response cap.
const MEDIA_CLEANUP_SCAN_RESPONSE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MEDIA_CLEANUP_STAGE_CHUNK_BYTES: usize = 1_000_000;
const MEDIA_CLEANUP_STAGE_TEXT_BYTES: usize = 300_000;
const MEDIA_CLEANUP_STAGE_STALE_MS: i64 = 24 * 60 * 60 * 1000;

// No index is defined on the cleanup tables: a run owns nearly every row of them, and with a
// 150,000-file run the plain scans measured several times faster than `(run_id, ...)` indexes.
const MEDIA_CLEANUP_SCHEMA: &str = "DEFINE TABLE IF NOT EXISTS trial_media_cleanup_stage SCHEMALESS;";

const RUN_BINDING: &str = "LET $run = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };\n";

/// Restores the text that `bind_literal_text_fields` shielded from the RPC's string coercion.
const DECODE: &str = r#"LET $decode = |$patch| object::from_entries(object::entries($patch).map(|$field| [
    $field[0], IF type::is_string($field[1]) {
        IF string::starts_with($field[1], '~') { string::slice($field[1], 1) } ELSE { $field[1] }
    } ELSE { $field[1] }
]));
"#;

const RUN_COLUMNS: &str = "vv_id AS id, roots_json, quarantine_root, status, stage, files_scanned, bytes_scanned, \
    duplicate_groups, reclaimable_bytes, last_error, created_at_ms, updated_at_ms";

const RUN_STATE: &str = r#"
SELECT scan_queue_json, stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1;
RETURN array::len(SELECT VALUE vv_id FROM job WHERE status = 'running');
"#;

const STAGE_STATE: &str = r#"
SELECT VALUE stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1;
RETURN array::len(SELECT VALUE vv_id FROM job WHERE status = 'running');
"#;

const RUN_ROOTS: &str = "SELECT VALUE roots_json FROM media_cleanup_run WHERE vv_id = $run LIMIT 1;";

const CREATE_RUN: &str = r#"
CREATE type::record('media_cleanup_run', $key) CONTENT {
    vv_id: $id, roots_json: string::slice($roots_json, 1), scan_queue_json: string::slice($roots_json, 1),
    quarantine_root: IF $quarantine_root = NULL OR $quarantine_root = NONE { NULL }
        ELSE { string::slice($quarantine_root, 1) },
    status: 'running', stage: 'inventory', files_scanned: 0, bytes_scanned: 0, duplicate_groups: 0,
    reclaimable_bytes: 0, last_error: NULL, created_at_ms: $now, updated_at_ms: $now
} RETURN NONE;
"#;

const PAUSE_RUN: &str =
    "UPDATE media_cleanup_run SET status = 'paused', updated_at_ms = $now WHERE vv_id = $run RETURN NONE;";

const STAGE_SWEEP: &str = "DELETE trial_media_cleanup_stage WHERE created_at_ms < $stale_before RETURN NONE;";

const STAGE_PUT: &str = r#"
CREATE type::record('trial_media_cleanup_stage', string::concat($nonce, '_', <string> $seq)) CONTENT {
    nonce: $nonce, seq: $seq, kind: $kind, rows: $rows, text: $text, created_at_ms: $now
} RETURN NONE;
"#;

const STAGE_LOAD: &str = r#"LET $stage_records = array::range(0, $stage_count).map(|$seq|
    type::record('trial_media_cleanup_stage', string::concat($stage_nonce, '_', <string> $seq)));
LET $staged = SELECT kind, seq, rows, text FROM $stage_records;
LET $stage_complete = array::len($staged) = $stage_count;
LET $staged_rows = |$kind| array::flatten((SELECT rows, seq FROM $staged WHERE kind = $kind ORDER BY seq ASC).rows);
"#;

const STAGE_DROP: &str = r#"DELETE array::range(0, $stage_count).map(|$seq|
    type::record('trial_media_cleanup_stage', string::concat($stage_nonce, '_', <string> $seq))) RETURN NONE;
"#;

const LIBRARY_PATHS: &str = "SELECT VALUE [vv_id, media_path] FROM library_item;";

const YOUTUBE_IDENTITIES: &str = "SELECT VALUE [library_item_id, media_id] FROM media_source_identity \
    WHERE service = 'youtube' AND library_item_id != NONE AND library_item_id != NULL;";

const CURRENT_OBSERVATIONS: &str = "SELECT VALUE [path, state, observed_at_ms] FROM media_availability_observation \
    WHERE invalidated_at_ms = NONE OR invalidated_at_ms = NULL;";

const INVENTORY_PUBLISH_BODY: &str = r#"
LET $running = array::len(SELECT VALUE vv_id FROM job WHERE status = 'running');
LET $current = SELECT VALUE id FROM media_cleanup_run
    WHERE vv_id = $run AND stage = 'inventory' AND crypto::sha256(scan_queue_json) = $queue_sha256;
LET $files = $staged_rows('files');
LET $pieces = SELECT VALUE text FROM (SELECT text, seq FROM $staged WHERE kind = 'queue' ORDER BY seq ASC);
LET $queue = array::join($pieces.map(|$piece| string::slice($piece, 1)), '');
LET $verdict = IF $running > 0 { 'jobs' } ELSE IF array::len($current) != 1 { 'changed' }
    ELSE IF !$stage_complete OR array::len($files) != $file_count
        OR crypto::sha256($queue) != $next_queue_sha256 { 'stage' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    FOR $entry IN $files {
        UPSERT type::record('media_cleanup_file', $entry.key) MERGE $decode($entry.row) RETURN NONE;
    };
    UPDATE $current SET scan_queue_json = $queue, stage = $next_stage, status = 'paused',
        files_scanned += $processed, bytes_scanned += $bytes, updated_at_ms = $now RETURN NONE;
};
"#;

const PREVIEW_STATE: &str = r#"
SELECT VALUE stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1;
RETURN array::len(SELECT VALUE id FROM media_cleanup_reconciliation_candidate WHERE run_id = $run LIMIT 1);
"#;

const RUN_FILES_FOR_RECONCILIATION: &str =
    "SELECT VALUE [path, library_item_id, size_bytes, file_identity] FROM media_cleanup_file WHERE run_id = $run;";

const PREVIEW_PUBLISH_BODY: &str = r#"
LET $existing = array::len(SELECT VALUE id FROM media_cleanup_reconciliation_candidate WHERE run_id = $run LIMIT 1);
LET $stage_now = (SELECT VALUE stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1)[0];
LET $media = $staged_rows('media_ids');
LET $candidates = $staged_rows('candidates');
LET $verdict = IF $existing != 0 { 'exists' }
    ELSE IF $stage_now = NONE OR $stage_now = NULL { 'missing' }
    ELSE IF $stage_now != 'reconciliation' { 'changed' }
    ELSE IF !$stage_complete OR array::len($media) != $media_count
        OR array::len($candidates) != $candidate_count { 'stage' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    FOR $entry IN $media {
        LET $patch = $decode($entry.row);
        UPDATE type::record('media_cleanup_file', $entry.key)
            SET media_id = $patch.media_id, updated_at_ms = $now
            WHERE run_id = $run AND (media_id = NONE OR media_id = NULL) RETURN NONE;
    };
    FOR $entry IN $candidates {
        CREATE type::record('media_cleanup_reconciliation_candidate', $entry.key)
            CONTENT $decode($entry.row) RETURN NONE;
    };
};
"#;

const CANDIDATES: &str = "SELECT candidate_id, kind, physical_path, library_item_id, library_path, evidence_kind, \
    evidence_value, disposition, destination_library_item_id, error \
    FROM media_cleanup_reconciliation_candidate WHERE run_id = $run;";

const PENDING_PREFIX_ROWS: &str = r#"
LET $sizes = SELECT size_bytes, count() AS members,
        count(prefix_sha256 = NONE OR prefix_sha256 = NULL) AS pending
    FROM media_cleanup_file WHERE run_id = $run GROUP BY size_bytes;
LET $eligible = array::slice(array::sort::asc(
    (SELECT VALUE size_bytes FROM $sizes WHERE members > 1 AND pending > 0)), 0, $limit);
SELECT path, size_bytes, modified_ms, file_identity, library_item_id, media_id FROM media_cleanup_file
    WHERE run_id = $run AND size_bytes IN $eligible AND (prefix_sha256 = NONE OR prefix_sha256 = NULL)
    ORDER BY size_bytes ASC, path ASC LIMIT $limit;
"#;

const PENDING_FULL_ROWS: &str = r#"
LET $stages = SELECT size_bytes, prefix_sha256, suffix_sha256, count() AS members,
        count(full_sha256 = NONE OR full_sha256 = NULL) AS pending
    FROM media_cleanup_file
    WHERE run_id = $run AND prefix_sha256 != NONE AND prefix_sha256 != NULL
        AND suffix_sha256 != NONE AND suffix_sha256 != NULL
    GROUP BY size_bytes, prefix_sha256, suffix_sha256;
LET $matched = SELECT size_bytes, prefix_sha256, suffix_sha256 FROM $stages WHERE members > 1 AND pending > 0;
LET $eligible = array::slice(array::sort::asc(array::distinct($matched.size_bytes)), 0, $limit);
LET $signatures = $matched.filter(|$group| $group.size_bytes IN $eligible)
    .map(|$group| [$group.size_bytes, $group.prefix_sha256, $group.suffix_sha256]);
SELECT path, size_bytes, modified_ms, file_identity, library_item_id, media_id FROM media_cleanup_file
    WHERE run_id = $run AND size_bytes IN $eligible AND (full_sha256 = NONE OR full_sha256 = NULL)
        AND [size_bytes, prefix_sha256, suffix_sha256] IN $signatures
    ORDER BY size_bytes ASC, path ASC LIMIT $limit;
"#;

const PENDING_HASH_COUNT: &str = "RETURN (SELECT count() AS total FROM media_cleanup_file \
    WHERE run_id = $run AND state IN ['inventoried', 'staged_hashed'] GROUP ALL)[0].total ?? 0;";

const DIGEST_CACHE_ROWS: &str = "SELECT path, size_bytes, modified_ms, prefix_sha256, suffix_sha256, full_sha256 \
    FROM $keys.map(|$key| type::record('media_file_digest_cache', $key));";

const HASH_PUBLISH: &str = r#"
LET $stage_now = (SELECT VALUE stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1)[0];
LET $running = array::len(SELECT VALUE vv_id FROM job WHERE status = 'running');
LET $entries = $rows.map(|$entry| object::extend($entry, { row: $decode($entry.row) }));
LET $stale = $entries.filter(|$entry| {
    LET $file = type::record('media_cleanup_file', $entry.key);
    RETURN $entry.ok AND !($file.run_id = $run AND $file.size_bytes = $entry.size_bytes
        AND $file.modified_ms = $entry.modified_ms
        AND ($file.file_identity ?? NULL) = ($entry.row.file_identity ?? NULL)
        AND (IF $full { $file.full_sha256 ?? NULL } ELSE { $file.prefix_sha256 ?? NULL }) = NULL);
});
LET $verdict = IF ($stage_now ?? '') != 'hashing' OR $running != 0 { 'boundary' }
    ELSE IF array::len($stale) != 0 { 'stale' } ELSE { 'ok' };
IF $verdict = 'ok' {
    FOR $entry IN $entries {
        LET $file = type::record('media_cleanup_file', $entry.key);
        IF $entry.ok {
            IF $full {
                UPDATE $file SET prefix_sha256 = $entry.row.prefix, suffix_sha256 = $entry.row.suffix,
                    full_sha256 = $entry.row.full, state = 'fully_hashed', last_error = NULL,
                    updated_at_ms = $now WHERE run_id = $run RETURN NONE;
            } ELSE {
                UPDATE $file SET prefix_sha256 = $entry.row.prefix, suffix_sha256 = $entry.row.suffix,
                    state = 'staged_hashed', last_error = NULL, updated_at_ms = $now
                    WHERE run_id = $run RETURN NONE;
            };
            LET $cache = type::record('media_file_digest_cache', $entry.cache_key);
            LET $old = SELECT size_bytes, modified_ms, full_sha256 FROM ONLY $cache;
            LET $same = $old != NONE AND $old != NULL AND $old.size_bytes = $entry.size_bytes
                AND $old.modified_ms = $entry.modified_ms;
            LET $new_full = IF $full { $entry.row.full } ELSE { NULL };
            LET $kept_full = IF $same { $new_full ?? $old.full_sha256 ?? NULL } ELSE { $new_full };
            UPSERT $cache SET path = $entry.row.path, size_bytes = $entry.size_bytes,
                modified_ms = $entry.modified_ms, prefix_sha256 = $entry.row.prefix,
                suffix_sha256 = $entry.row.suffix, full_sha256 = $kept_full, verified_at_ms = $now RETURN NONE;
        } ELSE {
            UPDATE $file SET state = 'attention', last_error = $entry.row.error, updated_at_ms = $now
                WHERE run_id = $run RETURN NONE;
        };
    };
    IF !$full {
        UPDATE media_cleanup_run SET status = 'paused', stage = 'hashing', updated_at_ms = $now
            WHERE vv_id = $run RETURN NONE;
    };
};
"#;

const FULLY_HASHED_FILES: &str = "SELECT VALUE [path, library_item_id, media_id, full_sha256, size_bytes, state] \
    FROM media_cleanup_file WHERE run_id = $run AND full_sha256 != NONE AND full_sha256 != NULL;";

const IDENTIFIED_FILES: &str = "SELECT VALUE [path, size_bytes, full_sha256, library_item_id, media_id] \
    FROM media_cleanup_file WHERE run_id = $run AND media_id != NONE AND media_id != NULL;";

const LIBRARY_MEDIA_FIELDS: &str = "SELECT vv_id AS id, duration_ms, width, height, container, video_codec, audio_codec \
    FROM $items.map(|$item| type::record('library_item', \
        IF $item.uuid_reference { $item.bound } ELSE { string::slice($item.bound, 1) }));";

const GROUPS_PUBLISH_BODY: &str = r#"
LET $stage_now = (SELECT VALUE stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1)[0];
LET $running = array::len(SELECT VALUE vv_id FROM job WHERE status = 'running');
LET $errors = $staged_rows('errors');
LET $groups = $staged_rows('groups');
LET $members = $staged_rows('members');
LET $variants = $staged_rows('variants');
LET $verdict = IF ($stage_now ?? '') != 'hashing' OR $running != 0 { 'boundary' }
    ELSE IF !$stage_complete OR array::len($errors) != $error_count OR array::len($groups) != $group_count
        OR array::len($members) != $member_count OR array::len($variants) != $variant_count { 'stage' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    DELETE media_cleanup_group WHERE run_id = $run RETURN NONE;
    UPDATE media_cleanup_file SET group_id = NULL
        WHERE run_id = $run AND group_id != NONE AND group_id != NULL RETURN NONE;
    FOR $entry IN $errors {
        LET $patch = $decode($entry.row);
        UPDATE type::record('media_cleanup_file', $entry.key) SET state = 'hash_error',
            last_error = $patch.error, group_id = NULL, updated_at_ms = $now
            WHERE run_id = $run RETURN NONE;
    };
    FOR $entry IN $groups {
        CREATE type::record('media_cleanup_group', $entry.key) CONTENT $decode($entry.row) RETURN NONE;
    };
    FOR $entry IN $members {
        LET $patch = $decode($entry.row);
        UPDATE type::record('media_cleanup_file', $entry.key) SET group_id = $patch.group_id
            WHERE run_id = $run RETURN NONE;
    };
    DELETE media_cleanup_variant WHERE run_id = $run RETURN NONE;
    FOR $entry IN $variants {
        CREATE type::record('media_cleanup_variant', $entry.key) CONTENT $decode($entry.row) RETURN NONE;
    };
    UPDATE media_cleanup_run SET status = 'review', stage = 'review',
        duplicate_groups = array::len(SELECT VALUE id FROM media_cleanup_group WHERE run_id = $run),
        reclaimable_bytes = $reclaimable, updated_at_ms = $now WHERE vv_id = $run RETURN NONE;
};
"#;

const GROUPS: &str = r#"
SELECT group_id, full_sha256, size_bytes, member_count, keeper_path, keeper_library_item_id,
    reclaimable_bytes, decision FROM media_cleanup_group WHERE run_id = $run;
SELECT path, library_item_id, media_id, state, group_id FROM media_cleanup_file
    WHERE run_id = $run AND group_id != NONE AND group_id != NULL;
"#;

const VARIANTS: &str = "SELECT variant_id, service, media_id, member_paths_json, evidence_json, status \
    FROM media_cleanup_variant WHERE run_id = $run;";

const DECISION_STATE: &str = r#"
SELECT VALUE stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1;
SELECT path, library_item_id FROM media_cleanup_file
    WHERE run_id = $run AND group_id = string::slice($group_id, 1);
"#;

const DECISION_PUBLISH: &str = r#"
LET $stage_now = (SELECT VALUE stage FROM media_cleanup_run WHERE vv_id = $run LIMIT 1)[0];
LET $verdict = IF $stage_now = 'review' { 'ok' } ELSE { 'changed' };
IF $verdict = 'ok' {
    UPDATE media_cleanup_group MERGE $decode($patch)
        WHERE run_id = $run AND group_id = string::slice($group_id, 1) RETURN NONE;
};
"#;

fn media_cleanup_refused(message: impl Into<String>) -> String {
    EngineError::InstallFailed(message.into()).to_string()
}

fn media_cleanup_engine_error(error: impl Into<EngineError>) -> String {
    error.into().to_string()
}

fn media_cleanup_text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn media_cleanup_required_text(value: &Value, column: &str) -> Result<String, String> {
    media_cleanup_text(value).ok_or_else(|| format!("Media cleanup row has no {column}"))
}

fn media_cleanup_integer(value: &Value, column: &str) -> Result<i64, String> {
    value.as_i64().ok_or_else(|| format!("Media cleanup row has no {column}"))
}

fn media_cleanup_rows(statements: &[Value], from_end: usize) -> Result<&Vec<Value>, String> {
    statements
        .len()
        .checked_sub(from_end + 1)
        .and_then(|index| statements.get(index))
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing media cleanup rows".to_string())
}

fn media_cleanup_scripted(parts: &[&str]) -> String {
    parts.concat()
}

fn media_cleanup_transaction(body: &str, staged: bool) -> String {
    let mut sql = String::from("BEGIN TRANSACTION;\n");
    sql.push_str(RUN_BINDING);
    sql.push_str(DECODE);
    if staged {
        sql.push_str(STAGE_LOAD);
    }
    sql.push_str(body);
    if staged {
        sql.push_str(STAGE_DROP);
    }
    sql.push_str("COMMIT TRANSACTION;\nRETURN { verdict: $verdict, stage: $stage_now, stale: $stale[0].row.path };\n");
    sql
}

fn media_cleanup_sha256(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// One literal text value for a request: shielded from the RPC's string coercion.
fn media_cleanup_literal(value: &str) -> Value {
    Value::String(format!("~{value}"))
}

fn media_cleanup_run_row(row: &Value) -> Result<MediaCleanupRun, String> {
    let count = |column: &str| media_cleanup_integer(&row[column], column);
    Ok(MediaCleanupRun {
        id: media_cleanup_required_text(&row["id"], "id")?,
        roots: serde_json::from_str(&media_cleanup_required_text(&row["roots_json"], "roots_json")?)
            .unwrap_or_default(),
        quarantine_root: media_cleanup_text(&row["quarantine_root"]),
        status: media_cleanup_required_text(&row["status"], "status")?,
        stage: media_cleanup_required_text(&row["stage"], "stage")?,
        files_scanned: usize::try_from(count("files_scanned")?).unwrap_or(0),
        bytes_scanned: u64::try_from(count("bytes_scanned")?).unwrap_or(0),
        duplicate_groups: usize::try_from(count("duplicate_groups")?).unwrap_or(0),
        reclaimable_bytes: u64::try_from(count("reclaimable_bytes")?).unwrap_or(0),
        last_error: media_cleanup_text(&row["last_error"]),
        created_at_ms: count("created_at_ms")?,
        updated_at_ms: count("updated_at_ms")?,
    })
}

fn media_cleanup_file_row(row: &Value) -> Result<CleanupFileRow, String> {
    Ok(CleanupFileRow {
        path: media_cleanup_required_text(&row["path"], "path")?,
        size_bytes: media_cleanup_integer(&row["size_bytes"], "size_bytes")?,
        modified_ms: media_cleanup_integer(&row["modified_ms"], "modified_ms")?,
        file_identity: media_cleanup_text(&row["file_identity"]),
        library_item_id: media_cleanup_text(&row["library_item_id"]),
        media_id: media_cleanup_text(&row["media_id"]),
    })
}

fn media_cleanup_file_key(run_id: &str, path: &str) -> Result<String, String> {
    localization_record_key(&[run_id, path])
}

/// Chunked upload of one publication; see the module note.
struct MediaCleanupStage<'a> {
    store: &'a SurrealTrial,
    nonce: String,
    count: usize,
    published: bool,
}

impl<'a> MediaCleanupStage<'a> {
    fn open(store: &'a SurrealTrial) -> Result<Self, String> {
        store.query(STAGE_SWEEP, json!({"stale_before": now_ms() - MEDIA_CLEANUP_STAGE_STALE_MS}))?;
        Ok(Self { store, nonce: format!("s{}", Uuid::new_v4().simple()), count: 0, published: false })
    }

    fn put(&mut self, kind: &str, rows: Value, text: Value) -> Result<(), String> {
        self.store.query(STAGE_PUT, json!({
            "nonce": self.nonce, "seq": self.count, "kind": kind, "rows": rows, "text": text, "now": now_ms(),
        }))?;
        self.count += 1;
        Ok(())
    }

    fn rows(&mut self, kind: &str, rows: Vec<Value>) -> Result<usize, String> {
        let total = rows.len();
        let mut chunk = Vec::new();
        let mut used = 0_usize;
        for row in rows {
            let size = serde_json::to_vec(&row).map_err(|error| error.to_string())?.len() + 1;
            if !chunk.is_empty() && used + size > MEDIA_CLEANUP_STAGE_CHUNK_BYTES {
                self.put(kind, Value::Array(std::mem::take(&mut chunk)), Value::Null)?;
                used = 0;
            }
            used += size;
            chunk.push(row);
        }
        if !chunk.is_empty() {
            self.put(kind, Value::Array(chunk), Value::Null)?;
        }
        Ok(total)
    }

    fn text(&mut self, kind: &str, text: &str) -> Result<(), String> {
        let mut rest = text;
        loop {
            let mut end = rest.len().min(MEDIA_CLEANUP_STAGE_TEXT_BYTES);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            let (piece, tail) = rest.split_at(end);
            self.put(kind, Value::Null, media_cleanup_literal(piece))?;
            if tail.is_empty() {
                return Ok(());
            }
            rest = tail;
        }
    }

    /// Runs the publishing transaction and returns its `{verdict, stale}` receipt.
    fn publish(mut self, body: &str, mut params: Value) -> Result<Value, String> {
        params["stage_nonce"] = json!(self.nonce);
        params["stage_count"] = json!(self.count);
        let result = self.store.query(&media_cleanup_transaction(body, true), params);
        // A refused transaction left its chunks behind, so `drop` removes them. When the request
        // itself failed the store may still be applying it: the chunks stay for the stale sweep.
        self.published = !matches!(&result, Err(error) if error == "SurrealDB statement failed"
            || error == "SurrealDB transaction conflicted");
        result?.pop().ok_or_else(|| "Missing media cleanup publication receipt".to_string())
    }
}

impl Drop for MediaCleanupStage<'_> {
    fn drop(&mut self) {
        if !self.published && self.count > 0 {
            let _ = self.store.query(
                STAGE_DROP,
                json!({"stage_nonce": self.nonce, "stage_count": self.count}),
            );
        }
    }
}

struct MediaCleanupInventoriedFile {
    path: String,
    size_bytes: i64,
    modified_ms: i64,
    file_identity: Option<String>,
    library_item_id: Option<String>,
    media_id: Option<String>,
}

struct MediaCleanupPreparedCandidate {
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
struct MediaCleanupPreparedReconciliation {
    media_ids: Vec<(String, String)>,
    candidates: Vec<MediaCleanupPreparedCandidate>,
}

#[derive(Clone)]
struct MediaCleanupHashedFile {
    path: String,
    library_item_id: Option<String>,
    media_id: Option<String>,
    full_sha256: String,
    size_bytes: i64,
    state: String,
}

struct MediaCleanupGroupPlan {
    group_id: String,
    hash: String,
    size: i64,
    members: Vec<MediaCleanupHashedFile>,
}

impl SurrealTrial {
    fn media_cleanup_read(&self, body: &str, run_id: &str) -> Result<Vec<Value>, String> {
        self.query_with_response_limit(
            &media_cleanup_scripted(&[RUN_BINDING, body]),
            identifier_binding(run_id),
            MEDIA_CLEANUP_SCAN_RESPONSE_BYTES,
        )
    }

    fn media_cleanup_ensure_schema(&self) -> Result<(), String> {
        let _writer = self.lock_trial_work()?;
        self.query(MEDIA_CLEANUP_SCHEMA, json!({})).map(|_| ())
    }

    pub fn desktop_media_cleanup_get(&self, run_id: &str) -> Result<Option<MediaCleanupRun>, String> {
        let sql = format!("SELECT {RUN_COLUMNS} FROM media_cleanup_run WHERE vv_id = $run LIMIT 1;");
        let statements = self.media_cleanup_read(&sql, run_id)?;
        media_cleanup_rows(&statements, 0)?.first().map(media_cleanup_run_row).transpose()
    }

    /// Canonical restart identity for cleanup work: the newest run row.
    pub fn desktop_media_cleanup_latest(&self) -> Result<Option<MediaCleanupRun>, String> {
        let sql = format!("SELECT {RUN_COLUMNS} FROM media_cleanup_run;");
        let statements = self.query(&sql, json!({}))?;
        let mut runs = media_cleanup_rows(&statements, 0)?
            .iter()
            .map(media_cleanup_run_row)
            .collect::<Result<Vec<_>, _>>()?;
        runs.sort_by(|left, right| {
            (right.created_at_ms, right.id.as_str()).cmp(&(left.created_at_ms, left.id.as_str()))
        });
        Ok(runs.into_iter().next())
    }

    fn media_cleanup_required_run(&self, run_id: &str) -> Result<MediaCleanupRun, String> {
        self.desktop_media_cleanup_get(run_id)?
            .ok_or_else(|| media_cleanup_refused("cleanup run not found"))
    }

    pub fn desktop_media_cleanup_create(
        &self, paths: &AppPaths, roots: Vec<String>, quarantine_root: Option<String>,
    ) -> Result<MediaCleanupRun, String> {
        let mut normalized_roots = Vec::new();
        for root in roots {
            let trimmed = root.trim();
            if trimmed.is_empty() {
                continue;
            }
            let path = PathBuf::from(trimmed);
            if !path.is_dir() {
                return Err(media_cleanup_refused(format!(
                    "cleanup inventory root is not an available directory: {}",
                    path.to_string_lossy()
                )));
            }
            normalized_roots.push(path.to_string_lossy().to_string());
        }
        normalized_roots.sort_by_key(|value| value.to_ascii_lowercase());
        normalized_roots.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        if normalized_roots.is_empty() {
            return Err(media_cleanup_refused(
                "at least one available cleanup inventory root is required",
            ));
        }
        let quarantine_root = quarantine_root
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Some(quarantine) = quarantine_root.as_deref() {
            let quarantine_path = Path::new(quarantine);
            if normalized_roots
                .iter()
                .any(|root| paths_overlap(paths, Path::new(root), quarantine_path))
            {
                return Err(media_cleanup_refused(
                    "quarantine folder must be outside every inventory root",
                ));
            }
        }

        self.media_cleanup_ensure_schema()?;
        let id = Uuid::new_v4().to_string();
        let roots_json = serde_json::to_string(&normalized_roots).map_err(media_cleanup_engine_error)?;
        {
            let _writer = self.lock_trial_work()?;
            self.query(CREATE_RUN, json!({
                "key": localization_record_key(&[&id])?,
                "id": id,
                "roots_json": media_cleanup_literal(&roots_json),
                "quarantine_root": quarantine_root.as_deref().map(media_cleanup_literal),
                "now": now_ms(),
            }))?;
        }
        self.desktop_media_cleanup_get(&id)?
            .ok_or_else(|| media_cleanup_refused("cleanup inventory run was not persisted"))
    }

    fn media_cleanup_pause(&self, run_id: &str) -> Result<(), String> {
        let _writer = self.lock_trial_work()?;
        let mut params = identifier_binding(run_id);
        params["now"] = json!(now_ms());
        self.query(&media_cleanup_scripted(&[RUN_BINDING, PAUSE_RUN]), params).map(|_| ())
    }

    /// Library items in id order, each with its YouTube media ids in order.
    fn media_cleanup_library_rows(&self) -> Result<Vec<(String, String, Vec<String>)>, String> {
        let items = self.query_with_response_limit(LIBRARY_PATHS, json!({}), MEDIA_CLEANUP_SCAN_RESPONSE_BYTES)?;
        let identities =
            self.query_with_response_limit(YOUTUBE_IDENTITIES, json!({}), MEDIA_CLEANUP_SCAN_RESPONSE_BYTES)?;
        let mut media_ids: HashMap<String, Vec<String>> = HashMap::new();
        for row in media_cleanup_rows(&identities, 0)? {
            let (Some(item_id), Some(media_id)) = (row[0].as_str(), row[1].as_str()) else {
                continue;
            };
            media_ids.entry(item_id.to_owned()).or_default().push(media_id.to_owned());
        }
        let mut rows = Vec::new();
        for row in media_cleanup_rows(&items, 0)? {
            let id = media_cleanup_required_text(&row[0], "library item id")?;
            let media_path = media_cleanup_required_text(&row[1], "library media path")?;
            let mut ids = media_ids.remove(&id).unwrap_or_default();
            ids.sort();
            rows.push((id, media_path, ids));
        }
        rows.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(rows)
    }

    fn media_cleanup_library_identity_by_normalized_path(
        &self, paths: &AppPaths,
    ) -> Result<HashMap<String, (Option<String>, Option<String>)>, String> {
        let mut out: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();
        for (item_id, path, media_ids) in self.media_cleanup_library_rows()? {
            let mut keys = vec![normalize_path_key(&path)];
            let resolved = root_rebind::resolve_active_alias_path(paths, Path::new(&path), false)
                .map_err(media_cleanup_engine_error)?;
            keys.push(normalize_path_key(&resolved.to_string_lossy()));
            if let Ok(canonical) = Path::new(&path).canonicalize() {
                keys.push(normalize_path_key(&canonical.to_string_lossy()));
            }
            keys.sort();
            keys.dedup();
            // The original walks the item joined to its identities: every joined row offers its
            // media id to every key, and an item without an identity offers none.
            let offered = if media_ids.is_empty() {
                vec![None]
            } else {
                media_ids.into_iter().map(Some).collect::<Vec<_>>()
            };
            for media_id in offered {
                for key in &keys {
                    let entry = out.entry(key.clone()).or_insert((Some(item_id.clone()), None));
                    if entry.0.is_none() {
                        entry.0 = Some(item_id.clone());
                    }
                    if entry.1.is_none() {
                        entry.1 = media_id.clone();
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn desktop_media_cleanup_inventory_advance(
        &self, paths: &AppPaths, run_id: &str, max_files: Option<usize>,
    ) -> Result<MediaCleanupAdvanceSummary, String> {
        let max_files = max_files.unwrap_or(500).clamp(1, 10_000);
        let state = self.media_cleanup_read(RUN_STATE, run_id)?;
        let row = media_cleanup_rows(&state, 1)?
            .first()
            .ok_or_else(|| media_cleanup_refused("cleanup run not found"))?;
        let stored_queue = media_cleanup_required_text(&row["scan_queue_json"], "scan_queue_json")?;
        let stage = media_cleanup_required_text(&row["stage"], "stage")?;
        let running = state.last().and_then(Value::as_i64).unwrap_or(0);
        let stored_entries =
            || serde_json::from_str::<Vec<String>>(&stored_queue).unwrap_or_default().len();
        if stage != "inventory" {
            return Ok(MediaCleanupAdvanceSummary {
                run: self.media_cleanup_required_run(run_id)?,
                processed_files: 0,
                remaining_inventory_entries: stored_entries(),
            });
        }
        if running > 0 {
            self.media_cleanup_pause(run_id)?;
            return Ok(MediaCleanupAdvanceSummary {
                run: self.media_cleanup_required_run(run_id)?,
                processed_files: 0,
                remaining_inventory_entries: stored_entries(),
            });
        }
        let mut queue: Vec<String> = serde_json::from_str(&stored_queue).map_err(media_cleanup_engine_error)?;
        let library_by_path = self.media_cleanup_library_identity_by_normalized_path(paths)?;
        let mut processed_files = 0_usize;
        let mut bytes_scanned = 0_u64;
        let mut inventoried = Vec::new();

        while processed_files < max_files {
            let Some(current) = queue.pop() else {
                break;
            };
            let path = PathBuf::from(&current);
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(value) => value,
                Err(_) => continue,
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                if let Ok(entries) = std::fs::read_dir(&path) {
                    let mut children = entries
                        .filter_map(|entry| entry.ok())
                        .map(|entry| entry.path().to_string_lossy().to_string())
                        .collect::<Vec<_>>();
                    children.sort_by_key(|value| value.to_ascii_lowercase());
                    queue.extend(children.into_iter().rev());
                }
                continue;
            }
            if !metadata.is_file() || !is_media_file(&path) {
                continue;
            }
            processed_files += 1;
            bytes_scanned = bytes_scanned.saturating_add(metadata.len());
            let canonical_path = path.canonicalize().unwrap_or(path);
            let path_text = canonical_path.to_string_lossy().to_string();
            let normalized = normalize_path_key(&path_text);
            let (library_item_id, media_id) = library_by_path
                .get(&normalized)
                .cloned()
                .unwrap_or((None, None));
            let file_modified_ms = modified_ms(&metadata);
            let file_identity = native_file_identity(&canonical_path).ok();
            inventoried.push(MediaCleanupInventoriedFile {
                path: path_text,
                size_bytes: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
                modified_ms: file_modified_ms,
                file_identity,
                library_item_id,
                media_id,
            });
        }
        let next_stage = if queue.is_empty() { "reconciliation" } else { "inventory" };
        let next_queue_json = serde_json::to_string(&queue).map_err(media_cleanup_engine_error)?;
        let now = now_ms();
        // `INSERT ... ON CONFLICT(run_id, path) DO UPDATE`: the last occurrence of a path wins.
        let mut rows: Vec<Value> = Vec::new();
        let mut positions: HashMap<String, usize> = HashMap::new();
        for file in inventoried {
            let key = media_cleanup_file_key(run_id, &file.path)?;
            let mut row = json!({
                "run_id": run_id, "path": file.path, "size_bytes": file.size_bytes,
                "modified_ms": file.modified_ms, "file_identity": file.file_identity,
                "library_item_id": file.library_item_id, "media_id": file.media_id,
                "prefix_sha256": null, "suffix_sha256": null, "full_sha256": null, "group_id": null,
                "state": "inventoried", "last_error": null, "updated_at_ms": now,
            });
            bind_literal_text_fields(&mut row)?;
            let entry = json!({"key": key, "row": row});
            match positions.get(&key) {
                Some(position) => rows[*position] = entry,
                None => {
                    positions.insert(key, rows.len());
                    rows.push(entry);
                }
            }
        }

        self.media_cleanup_ensure_schema()?;
        let receipt = {
            let _writer = self.lock_trial_work()?;
            let mut staged = MediaCleanupStage::open(self)?;
            let file_count = staged.rows("files", rows)?;
            staged.text("queue", &next_queue_json)?;
            let mut params = identifier_binding(run_id);
            params["queue_sha256"] = json!(media_cleanup_sha256(&stored_queue));
            params["next_queue_sha256"] = json!(media_cleanup_sha256(&next_queue_json));
            params["file_count"] = json!(file_count);
            params["next_stage"] = json!(next_stage);
            params["processed"] = json!(i64::try_from(processed_files).unwrap_or(i64::MAX));
            params["bytes"] = json!(i64::try_from(bytes_scanned).unwrap_or(i64::MAX));
            params["now"] = json!(now);
            staged.publish(INVENTORY_PUBLISH_BODY, params)?
        };
        match receipt["verdict"].as_str() {
            Some("ok") => {}
            Some("jobs") => {
                return Err(media_cleanup_refused(
                    "cleanup inventory lost its zero-running-jobs boundary",
                ))
            }
            Some("changed") => {
                return Err(media_cleanup_refused(
                    "cleanup inventory state changed while filesystem scanning was in progress; retry",
                ))
            }
            _ => {
                return Err(media_cleanup_refused(
                    "cleanup inventory state changed before publication; retry",
                ))
            }
        }
        Ok(MediaCleanupAdvanceSummary {
            run: self.media_cleanup_required_run(run_id)?,
            processed_files,
            remaining_inventory_entries: queue.len(),
        })
    }

    fn media_cleanup_reconciliation_summary(
        &self, run_id: &str,
    ) -> Result<MediaCleanupReconciliationSummary, String> {
        let statements = self.media_cleanup_read(CANDIDATES, run_id)?;
        let mut candidates = media_cleanup_rows(&statements, 0)?
            .iter()
            .map(|row| {
                Ok(MediaCleanupReconciliationCandidate {
                    candidate_id: media_cleanup_required_text(&row["candidate_id"], "candidate_id")?,
                    kind: media_cleanup_required_text(&row["kind"], "kind")?,
                    physical_path: media_cleanup_text(&row["physical_path"]),
                    library_item_id: media_cleanup_text(&row["library_item_id"]),
                    library_path: media_cleanup_text(&row["library_path"]),
                    evidence_kind: media_cleanup_required_text(&row["evidence_kind"], "evidence_kind")?,
                    evidence_value: media_cleanup_text(&row["evidence_value"]),
                    disposition: media_cleanup_required_text(&row["disposition"], "disposition")?,
                    destination_library_item_id: media_cleanup_text(&row["destination_library_item_id"]),
                    error: media_cleanup_text(&row["error"]),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        candidates.sort_by(|left, right| {
            (left.disposition.as_str(), left.candidate_id.as_str())
                .cmp(&(right.disposition.as_str(), right.candidate_id.as_str()))
        });
        let count = |wanted: &str| candidates.iter().filter(|row| row.disposition == wanted).count();
        Ok(MediaCleanupReconciliationSummary {
            run_id: run_id.to_string(),
            deterministic_relinks: count("deterministic_relink"),
            physical_files_to_index: count("index_new"),
            review_only: count("review_only"),
            applied: count("applied"),
            failed: candidates
                .iter()
                .filter(|row| row.error.is_some() && row.disposition != "applied")
                .count(),
            candidates,
        })
    }

    fn media_cleanup_prepare_reconciliation(
        &self, paths: &AppPaths, run_id: &str,
    ) -> Result<MediaCleanupPreparedReconciliation, String> {
        #[derive(Clone)]
        struct PhysicalRow {
            path: String,
            library_item_id: Option<String>,
            size_bytes: i64,
            file_identity: Option<String>,
            youtube_id: Option<String>,
            filename_key: String,
        }
        #[derive(Clone)]
        struct LibraryRow {
            id: String,
            media_path: String,
            youtube_ids: Vec<String>,
            filename_key: String,
        }

        let mut prepared = MediaCleanupPreparedReconciliation::default();
        let root_statements = self.media_cleanup_read(RUN_ROOTS, run_id)?;
        let roots_json = media_cleanup_rows(&root_statements, 0)?
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| media_cleanup_refused("cleanup run not found"))?;
        let roots = serde_json::from_str::<Vec<String>>(roots_json).map_err(media_cleanup_engine_error)?;
        let file_statements = self.media_cleanup_read(RUN_FILES_FOR_RECONCILIATION, run_id)?;
        let mut physical_rows = media_cleanup_rows(&file_statements, 0)?
            .iter()
            .map(|row| {
                let path = media_cleanup_required_text(&row[0], "path")?;
                Ok(PhysicalRow {
                    youtube_id: youtube_id_from_media_filename(&path),
                    filename_key: media_filename_key(&path),
                    path,
                    library_item_id: media_cleanup_text(&row[1]),
                    size_bytes: media_cleanup_integer(&row[2], "size_bytes")?,
                    file_identity: media_cleanup_text(&row[3]),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        physical_rows.sort_by(|left, right| left.path.cmp(&right.path));

        let mut library_rows = Vec::new();
        for (id, media_path, youtube_ids) in self.media_cleanup_library_rows()? {
            if !path_within_roots(paths, &media_path, &roots) {
                continue;
            }
            library_rows.push(LibraryRow {
                filename_key: media_filename_key(&media_path),
                id,
                media_path,
                youtube_ids,
            });
        }

        let mut physical_by_youtube: HashMap<String, Vec<String>> = HashMap::new();
        let mut physical_by_filename: HashMap<String, Vec<String>> = HashMap::new();
        for row in physical_rows.iter().filter(|row| row.library_item_id.is_none()) {
            if let Some(media_id) = row.youtube_id.as_ref() {
                physical_by_youtube.entry(media_id.clone()).or_default().push(row.path.clone());
                prepared.media_ids.push((row.path.clone(), media_id.clone()));
            }
            physical_by_filename.entry(row.filename_key.clone()).or_default().push(row.path.clone());
        }
        let mut library_by_youtube: HashMap<String, Vec<String>> = HashMap::new();
        let mut library_by_filename: HashMap<String, Vec<String>> = HashMap::new();
        for row in &library_rows {
            for media_id in &row.youtube_ids {
                library_by_youtube.entry(media_id.clone()).or_default().push(row.id.clone());
            }
            library_by_filename.entry(row.filename_key.clone()).or_default().push(row.id.clone());
        }

        let mut matched_library_items = HashSet::new();
        let mut ambiguous_library_items = HashSet::new();
        for row in physical_rows.iter().filter(|row| row.library_item_id.is_none()) {
            let (evidence_kind, evidence_value, candidates, physical_matches) = row
                .youtube_id
                .as_ref()
                .filter(|id| library_by_youtube.contains_key(*id))
                .map(|id| {
                    (
                        "youtube_id".to_string(),
                        Some(id.clone()),
                        library_by_youtube.get(id).cloned().unwrap_or_default(),
                        physical_by_youtube.get(id).map_or(0, Vec::len),
                    )
                })
                .unwrap_or_else(|| {
                    (
                        "exact_filename".to_string(),
                        Some(row.filename_key.clone()),
                        library_by_filename.get(&row.filename_key).cloned().unwrap_or_default(),
                        physical_by_filename.get(&row.filename_key).map_or(0, Vec::len),
                    )
                });
            if candidates.len() != 1 || physical_matches != 1 {
                ambiguous_library_items.extend(candidates.iter().cloned());
            }
            let unique_library = (candidates.len() == 1 && physical_matches == 1)
                .then(|| library_rows.iter().find(|item| item.id == candidates[0]))
                .flatten();
            let (library_item_id, library_path, kind, disposition) = if let Some(item) = unique_library {
                matched_library_items.insert(item.id.clone());
                let (kind, disposition) = if row.file_identity.is_none() {
                    ("file_identity_unavailable", "review_only")
                } else {
                    match std::fs::metadata(&item.media_path) {
                        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => {
                            ("zero_byte_library_path", "deterministic_relink")
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            ("missing_library_path", "deterministic_relink")
                        }
                        Ok(_) => ("physical_and_library_both_present", "review_only"),
                        Err(_) => ("library_path_unavailable", "review_only"),
                    }
                };
                (Some(item.id.clone()), Some(item.media_path.clone()), kind, disposition)
            } else if candidates.is_empty() {
                if row.file_identity.is_some() {
                    (None, None, "physical_only", "index_new")
                } else {
                    (None, None, "file_identity_unavailable", "review_only")
                }
            } else {
                (None, None, "ambiguous_match", "review_only")
            };
            prepared.candidates.push(MediaCleanupPreparedCandidate {
                candidate_id: stable_cleanup_candidate_id(run_id, &row.path, library_item_id.as_deref()),
                kind: kind.to_string(),
                physical_path: Some(row.path.clone()),
                library_item_id,
                library_path,
                evidence_kind,
                evidence_value,
                disposition: disposition.to_string(),
            });
        }

        // Newest current observation per path (`ORDER BY observed_at_ms DESC LIMIT 1`).
        let observation_statements = self.query_with_response_limit(
            CURRENT_OBSERVATIONS,
            json!({}),
            MEDIA_CLEANUP_SCAN_RESPONSE_BYTES,
        )?;
        let mut observations: HashMap<String, (i64, String)> = HashMap::new();
        for row in media_cleanup_rows(&observation_statements, 0)? {
            let (Some(path), Some(observed_state)) = (row[0].as_str(), row[1].as_str()) else {
                continue;
            };
            let observed_at_ms = row[2].as_i64().unwrap_or(0);
            match observations.get(path) {
                Some((newest, _)) if *newest >= observed_at_ms => {}
                _ => {
                    observations.insert(path.to_owned(), (observed_at_ms, observed_state.to_owned()));
                }
            }
        }

        let inventoried_keys = physical_rows
            .iter()
            .flat_map(|row| path_identity_keys(paths, &row.path))
            .collect::<HashSet<_>>();
        for row in library_rows.iter().filter(|row| !matched_library_items.contains(&row.id)) {
            let library_keys = path_identity_keys(paths, &row.media_path);
            let inventoried = library_keys.iter().any(|key| inventoried_keys.contains(key));
            let observation = observations.get(&row.media_path).map(|(_, observed)| observed.as_str());
            let zero_byte = physical_rows.iter().any(|physical| {
                physical.size_bytes == 0
                    && path_identity_keys(paths, &physical.path)
                        .iter()
                        .any(|key| library_keys.contains(key))
            });
            if !ambiguous_library_items.contains(&row.id)
                && !zero_byte
                && (inventoried || observation != Some("missing"))
            {
                continue;
            }
            prepared.candidates.push(MediaCleanupPreparedCandidate {
                candidate_id: stable_cleanup_candidate_id(run_id, &row.media_path, Some(&row.id)),
                kind: if zero_byte { "zero_byte_library_path" } else { "missing_library_path" }.to_string(),
                physical_path: None,
                library_item_id: Some(row.id.clone()),
                library_path: Some(row.media_path.clone()),
                evidence_kind: "no_unique_physical_match".to_string(),
                evidence_value: None,
                disposition: "review_only".to_string(),
            });
        }
        Ok(prepared)
    }

    /// Like the original, the first preview of a run in the reconciliation stage persists its
    /// candidates (and the media ids read from file names); every later call only reads them.
    pub fn desktop_media_cleanup_reconciliation_preview(
        &self, paths: &AppPaths, run_id: &str,
    ) -> Result<MediaCleanupReconciliationSummary, String> {
        let state = self.media_cleanup_read(PREVIEW_STATE, run_id)?;
        let stage = media_cleanup_rows(&state, 1)?
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| media_cleanup_refused("cleanup run not found"))?
            .to_owned();
        if stage == "inventory" {
            return Err(media_cleanup_refused("finish inventory before preparing reconciliation"));
        }
        let existing = state.last().and_then(Value::as_i64).unwrap_or(0);
        if existing == 0 && stage == "reconciliation" {
            let prepared = self.media_cleanup_prepare_reconciliation(paths, run_id)?;
            let now = now_ms();
            let mut media_rows = Vec::with_capacity(prepared.media_ids.len());
            for (path, media_id) in prepared.media_ids {
                let mut row = json!({"media_id": media_id});
                bind_literal_text_fields(&mut row)?;
                media_rows.push(json!({"key": media_cleanup_file_key(run_id, &path)?, "row": row}));
            }
            let mut candidate_rows = Vec::with_capacity(prepared.candidates.len());
            for candidate in prepared.candidates {
                let key = localization_record_key(&[run_id, &candidate.candidate_id])?;
                let mut row = json!({
                    "run_id": run_id, "candidate_id": candidate.candidate_id, "kind": candidate.kind,
                    "physical_path": candidate.physical_path, "library_item_id": candidate.library_item_id,
                    "library_path": candidate.library_path, "evidence_kind": candidate.evidence_kind,
                    "evidence_value": candidate.evidence_value, "disposition": candidate.disposition,
                    "destination_library_item_id": null, "error": null, "applied_at_ms": null,
                    "created_at_ms": now, "updated_at_ms": now,
                });
                bind_literal_text_fields(&mut row)?;
                candidate_rows.push(json!({"key": key, "row": row}));
            }
            self.media_cleanup_ensure_schema()?;
            let receipt = {
                let _writer = self.lock_trial_work()?;
                let mut staged = MediaCleanupStage::open(self)?;
                let media_count = staged.rows("media_ids", media_rows)?;
                let candidate_count = staged.rows("candidates", candidate_rows)?;
                let mut params = identifier_binding(run_id);
                params["media_count"] = json!(media_count);
                params["candidate_count"] = json!(candidate_count);
                params["now"] = json!(now);
                staged.publish(PREVIEW_PUBLISH_BODY, params)?
            };
            match receipt["verdict"].as_str() {
                Some("ok") | Some("exists") => {}
                Some("missing") => return Err(media_cleanup_refused("cleanup run not found")),
                _ => {
                    return Err(media_cleanup_refused(
                        "cleanup reconciliation state changed while evidence was prepared; retry",
                    ))
                }
            }
        }
        self.media_cleanup_reconciliation_summary(run_id)
    }

    fn media_cleanup_pending_hash_rows(&self, run_id: &str) -> Result<usize, String> {
        let statements = self.media_cleanup_read(PENDING_HASH_COUNT, run_id)?;
        let count = statements.last().and_then(Value::as_i64).unwrap_or(0);
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    fn media_cleanup_pending_rows(
        &self, run_id: &str, limit: usize, full: bool,
    ) -> Result<Vec<CleanupFileRow>, String> {
        let mut params = identifier_binding(run_id);
        params["limit"] = json!(i64::try_from(limit).unwrap_or(i64::MAX));
        let body = if full { PENDING_FULL_ROWS } else { PENDING_PREFIX_ROWS };
        let statements = self.query_with_response_limit(
            &media_cleanup_scripted(&[RUN_BINDING, body]),
            params,
            MEDIA_CLEANUP_SCAN_RESPONSE_BYTES,
        )?;
        let mut rows = media_cleanup_rows(&statements, 0)?
            .iter()
            .map(media_cleanup_file_row)
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by(|left, right| {
            (left.size_bytes, left.path.as_str()).cmp(&(right.size_bytes, right.path.as_str()))
        });
        Ok(rows)
    }

    fn media_cleanup_publish_hashes(
        &self, run_id: &str, rows: &[CleanupFileRow], full: bool,
    ) -> Result<(), String> {
        let mut cache_keys = Vec::with_capacity(rows.len());
        for row in rows {
            cache_keys.push(localization_record_key(&[&row.path])?);
        }
        let cache_statements = self.query(DIGEST_CACHE_ROWS, json!({"keys": &cache_keys}))?;
        let mut cached: HashMap<String, (Option<String>, Option<String>, Option<String>)> = HashMap::new();
        let wanted = rows
            .iter()
            .map(|row| (row.path.as_str(), (row.size_bytes, row.modified_ms)))
            .collect::<HashMap<_, _>>();
        for row in media_cleanup_rows(&cache_statements, 0)? {
            let Some(path) = row["path"].as_str() else {
                continue;
            };
            let snapshot = (row["size_bytes"].as_i64().unwrap_or(-1), row["modified_ms"].as_i64().unwrap_or(-1));
            if wanted.get(path) == Some(&snapshot) {
                cached.insert(path.to_owned(), (
                    media_cleanup_text(&row["prefix_sha256"]),
                    media_cleanup_text(&row["suffix_sha256"]),
                    media_cleanup_text(&row["full_sha256"]),
                ));
            }
        }
        let results = rows
            .iter()
            .map(|row| staged_hashes_with_snapshot_cache(row, full, cached.get(&row.path)))
            .collect::<Vec<_>>();
        let mut entries = Vec::with_capacity(rows.len());
        for ((row, result), cache_key) in rows.iter().zip(results).zip(cache_keys) {
            let literal = |value: &str| media_cleanup_literal(value);
            let (ok, prefix, suffix, digest, error) = match result {
                Ok((prefix, suffix, digest)) => (
                    true,
                    literal(&prefix),
                    literal(&suffix),
                    if full { literal(&digest) } else { Value::Null },
                    Value::Null,
                ),
                Err(error) => (
                    false,
                    Value::Null,
                    Value::Null,
                    Value::Null,
                    literal(&error.to_string().chars().take(2000).collect::<String>()),
                ),
            };
            entries.push(json!({
                "key": media_cleanup_file_key(run_id, &row.path)?, "cache_key": cache_key, "ok": ok,
                "size_bytes": row.size_bytes, "modified_ms": row.modified_ms,
                "row": {
                    "path": literal(&row.path), "file_identity": row.file_identity.as_deref().map(literal),
                    "prefix": prefix, "suffix": suffix, "full": digest, "error": error,
                },
            }));
        }
        let mut params = identifier_binding(run_id);
        params["rows"] = Value::Array(entries);
        params["full"] = json!(full);
        params["now"] = json!(now_ms());
        let receipt = {
            let _writer = self.lock_trial_work()?;
            self.query(&media_cleanup_transaction(HASH_PUBLISH, false), params)?
                .pop()
                .ok_or_else(|| "Missing media cleanup publication receipt".to_string())?
        };
        match receipt["verdict"].as_str() {
            Some("ok") => Ok(()),
            Some("stale") => Err(media_cleanup_refused(format!(
                "cleanup hash snapshot changed before publication: {}; retry",
                receipt["stale"].as_str().unwrap_or_default()
            ))),
            _ => Err(media_cleanup_refused(
                "cleanup hashing state changed while file I/O was in progress; retry",
            )),
        }
    }

    fn media_cleanup_build_duplicate_groups(&self, run_id: &str) -> Result<(), String> {
        let statements = self.media_cleanup_read(FULLY_HASHED_FILES, run_id)?;
        let mut by_digest: HashMap<(String, i64), Vec<MediaCleanupHashedFile>> = HashMap::new();
        for row in media_cleanup_rows(&statements, 0)? {
            let file = MediaCleanupHashedFile {
                path: media_cleanup_required_text(&row[0], "path")?,
                library_item_id: media_cleanup_text(&row[1]),
                media_id: media_cleanup_text(&row[2]),
                full_sha256: media_cleanup_required_text(&row[3], "full_sha256")?,
                size_bytes: media_cleanup_integer(&row[4], "size_bytes")?,
                state: media_cleanup_required_text(&row[5], "state")?,
            };
            by_digest.entry((file.full_sha256.clone(), file.size_bytes)).or_default().push(file);
        }
        // `GROUP BY full_sha256, size_bytes HAVING COUNT(*) > 1` counts fully hashed rows only;
        // the member query that follows takes every row with that digest and size.
        let mut digests = by_digest
            .into_iter()
            .filter(|(_, files)| files.iter().filter(|file| file.state == "fully_hashed").count() > 1)
            .collect::<Vec<_>>();
        digests.sort_by(|left, right| left.0.cmp(&right.0));

        let mut plans = Vec::new();
        let mut byte_errors = Vec::new();
        for ((hash, size), mut candidates) in digests {
            candidates.sort_by(|left, right| {
                (left.media_id.is_none(), left.library_item_id.is_none(), left.path.to_ascii_lowercase())
                    .cmp(&(right.media_id.is_none(), right.library_item_id.is_none(), right.path.to_ascii_lowercase()))
            });
            let mut byte_clusters: Vec<Vec<MediaCleanupHashedFile>> = Vec::new();
            for candidate in candidates {
                let mut placed = false;
                for cluster in &mut byte_clusters {
                    match files_have_identical_bytes(Path::new(&cluster[0].path), Path::new(&candidate.path)) {
                        Ok(true) => {
                            cluster.push(candidate.clone());
                            placed = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(error) => {
                            byte_errors
                                .push((candidate.path.clone(), format!("byte confirmation failed: {error}")));
                            placed = true;
                            break;
                        }
                    }
                }
                if !placed {
                    byte_clusters.push(vec![candidate]);
                }
            }
            let mut duplicate_cluster_index = 0_usize;
            for cluster in byte_clusters.into_iter().filter(|cluster| cluster.len() > 1) {
                let group_id = if duplicate_cluster_index == 0 {
                    format!("sha256:{hash}")
                } else {
                    format!("sha256:{hash}:bytes:{duplicate_cluster_index}")
                };
                duplicate_cluster_index += 1;
                plans.push(MediaCleanupGroupPlan { group_id, hash: hash.clone(), size, members: cluster });
            }
        }

        let now = now_ms();
        let mut error_rows = Vec::with_capacity(byte_errors.len());
        let mut failed_paths = HashSet::new();
        for (path, error) in byte_errors {
            error_rows.push(json!({
                "key": media_cleanup_file_key(run_id, &path)?, "row": {"error": media_cleanup_literal(&error)},
            }));
            failed_paths.insert(path);
        }
        let mut group_rows = Vec::with_capacity(plans.len());
        let mut member_rows = Vec::new();
        let mut group_by_path: HashMap<String, String> = HashMap::new();
        let mut reclaimable_total = 0_i64;
        for plan in &plans {
            let count = i64::try_from(plan.members.len()).unwrap_or(i64::MAX);
            let reclaimable = plan.size.saturating_mul(count.saturating_sub(1));
            reclaimable_total = reclaimable_total.saturating_add(reclaimable);
            let keeper = &plan.members[0];
            let mut row = json!({
                "run_id": run_id, "group_id": plan.group_id, "full_sha256": plan.hash,
                "size_bytes": plan.size, "member_count": count, "keeper_path": keeper.path,
                "keeper_library_item_id": keeper.library_item_id, "reclaimable_bytes": reclaimable,
                "decision": "pending", "decision_at_ms": null, "created_at_ms": now, "updated_at_ms": now,
            });
            bind_literal_text_fields(&mut row)?;
            group_rows.push(json!({"key": localization_record_key(&[run_id, &plan.group_id])?, "row": row}));
            for member in &plan.members {
                member_rows.push(json!({
                    "key": media_cleanup_file_key(run_id, &member.path)?,
                    "row": {"group_id": media_cleanup_literal(&plan.group_id)},
                }));
                group_by_path.insert(member.path.clone(), plan.group_id.clone());
            }
        }

        self.media_cleanup_ensure_schema()?;
        // The variant evidence is derived from the rows as they will stand after this
        // publication. Every cleanup writer holds this lock, so they cannot change in between.
        let _writer = self.lock_trial_work()?;
        let variant_rows = self.media_cleanup_variant_rows(run_id, &group_by_path, &failed_paths, now)?;
        let mut staged = MediaCleanupStage::open(self)?;
        let error_count = staged.rows("errors", error_rows)?;
        let group_count = staged.rows("groups", group_rows)?;
        let member_count = staged.rows("members", member_rows)?;
        let variant_count = staged.rows("variants", variant_rows)?;
        let mut params = identifier_binding(run_id);
        params["error_count"] = json!(error_count);
        params["group_count"] = json!(group_count);
        params["member_count"] = json!(member_count);
        params["variant_count"] = json!(variant_count);
        params["reclaimable"] = json!(reclaimable_total);
        params["now"] = json!(now);
        let receipt = staged.publish(GROUPS_PUBLISH_BODY, params)?;
        match receipt["verdict"].as_str() {
            Some("ok") => Ok(()),
            _ => Err(media_cleanup_refused(
                "cleanup hashing state changed while file I/O was in progress; retry",
            )),
        }
    }

    /// `build_variant_review_rows`: one review row per YouTube media id held by several files.
    fn media_cleanup_variant_rows(
        &self, run_id: &str, group_by_path: &HashMap<String, String>, failed_paths: &HashSet<String>, now: i64,
    ) -> Result<Vec<Value>, String> {
        struct Member {
            path: String,
            size_bytes: i64,
            full_sha256: Option<String>,
            library_item_id: Option<String>,
        }
        let statements = self.media_cleanup_read(IDENTIFIED_FILES, run_id)?;
        let mut by_media: HashMap<String, Vec<Member>> = HashMap::new();
        for row in media_cleanup_rows(&statements, 0)? {
            let media_id = media_cleanup_required_text(&row[4], "media_id")?;
            by_media.entry(media_id).or_default().push(Member {
                path: media_cleanup_required_text(&row[0], "path")?,
                size_bytes: media_cleanup_integer(&row[1], "size_bytes")?,
                full_sha256: media_cleanup_text(&row[2]),
                library_item_id: media_cleanup_text(&row[3]),
            });
        }
        let mut shared = by_media.into_iter().filter(|(_, members)| members.len() > 1).collect::<Vec<_>>();
        shared.sort_by(|left, right| left.0.cmp(&right.0));

        let item_ids = shared
            .iter()
            .flat_map(|(_, members)| members.iter().filter_map(|member| member.library_item_id.clone()))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut library: HashMap<String, Value> = HashMap::new();
        for chunk in item_ids.chunks(500) {
            let items = chunk.iter().map(|id| identifier_binding(id)).collect::<Vec<_>>();
            let statements = self.query(LIBRARY_MEDIA_FIELDS, json!({"items": items}))?;
            for row in media_cleanup_rows(&statements, 0)? {
                if let Some(id) = row["id"].as_str() {
                    library.insert(id.to_owned(), row.clone());
                }
            }
        }

        let mut rows = Vec::with_capacity(shared.len());
        for (media_id, mut members) in shared {
            members.sort_by_key(|member| member.path.to_ascii_lowercase());
            let members = members
                .into_iter()
                .map(|member| {
                    let item = member.library_item_id.as_ref().and_then(|id| library.get(id));
                    let integer = |column: &str| item.and_then(|item| item[column].as_i64());
                    let text = |column: &str| item.and_then(|item| media_cleanup_text(&item[column]));
                    let group_id = (!failed_paths.contains(&member.path))
                        .then(|| group_by_path.get(&member.path).cloned())
                        .flatten();
                    json!({
                        "path": member.path,
                        "size_bytes": member.size_bytes,
                        "full_sha256": member.full_sha256,
                        "byte_confirmed_group_id": group_id,
                        "library_item_id": member.library_item_id,
                        "duration_ms": integer("duration_ms"),
                        "width": integer("width"),
                        "height": integer("height"),
                        "container": text("container"),
                        "video_codec": text("video_codec"),
                        "audio_codec": text("audio_codec"),
                    })
                })
                .collect::<Vec<_>>();
            let member_paths = members
                .iter()
                .filter_map(|member| member.get("path").and_then(|value| value.as_str()))
                .map(str::to_string)
                .collect::<Vec<_>>();
            let full_hash_count = members
                .iter()
                .filter(|member| member.get("full_sha256").is_some_and(|value| !value.is_null()))
                .count();
            let exact_hashes = members
                .iter()
                .filter_map(|member| member.get("full_sha256").and_then(|value| value.as_str()))
                .collect::<HashSet<_>>();
            let byte_confirmed_groups = members
                .iter()
                .filter_map(|member| member.get("byte_confirmed_group_id").and_then(|value| value.as_str()))
                .collect::<HashSet<_>>();
            let byte_confirmation_complete = byte_confirmed_groups.len() == 1
                && members
                    .iter()
                    .all(|member| member.get("byte_confirmed_group_id").is_some_and(|value| !value.is_null()));
            let metadata_complete = members.iter().all(|member| {
                member.get("duration_ms").is_some_and(|value| !value.is_null())
                    && member.get("container").is_some_and(|value| !value.is_null())
                    && member.get("video_codec").is_some_and(|value| !value.is_null())
            });
            let evidence = json!({
                "classification": if full_hash_count == members.len()
                    && exact_hashes.len() == 1
                    && byte_confirmation_complete
                {
                    "same_identity_exact_bytes"
                } else {
                    "same_identity_variant_review"
                },
                "byte_confirmation_complete": byte_confirmation_complete,
                "metadata_complete": metadata_complete,
                "members": members,
            });
            let variant_id = stable_variant_id(run_id, "youtube", &media_id);
            let mut row = json!({
                "run_id": run_id, "variant_id": variant_id, "service": "youtube", "media_id": media_id,
                "member_paths_json": serde_json::to_string(&member_paths).map_err(media_cleanup_engine_error)?,
                "evidence_json": serde_json::to_string(&evidence).map_err(media_cleanup_engine_error)?,
                "status": "review_only", "created_at_ms": now, "updated_at_ms": now,
            });
            bind_literal_text_fields(&mut row)?;
            rows.push(json!({"key": localization_record_key(&[run_id, &variant_id])?, "row": row}));
        }
        Ok(rows)
    }

    pub fn desktop_media_cleanup_hash_advance(
        &self, run_id: &str, max_files: Option<usize>,
    ) -> Result<MediaCleanupAdvanceSummary, String> {
        let max_files = max_files.unwrap_or(25).clamp(1, 500);
        let state = self.media_cleanup_read(STAGE_STATE, run_id)?;
        let stage = media_cleanup_rows(&state, 1)?
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| media_cleanup_refused("cleanup run not found"))?
            .to_owned();
        if stage == "inventory" {
            return Err(media_cleanup_refused("finish inventory before hashing"));
        }
        if stage == "reconciliation" {
            return Err(media_cleanup_refused(
                "review and apply the reconciliation preview before hashing",
            ));
        }
        if stage == "review" || stage == "complete" {
            return Ok(MediaCleanupAdvanceSummary {
                run: self.media_cleanup_required_run(run_id)?,
                processed_files: 0,
                remaining_inventory_entries: 0,
            });
        }
        if state.last().and_then(Value::as_i64).unwrap_or(0) > 0 {
            self.media_cleanup_pause(run_id)?;
            return Ok(MediaCleanupAdvanceSummary {
                run: self.media_cleanup_required_run(run_id)?,
                processed_files: 0,
                remaining_inventory_entries: self.media_cleanup_pending_hash_rows(run_id)?,
            });
        }
        for full in [false, true] {
            let rows = self.media_cleanup_pending_rows(run_id, max_files, full)?;
            if !rows.is_empty() {
                self.media_cleanup_publish_hashes(run_id, &rows, full)?;
                return Ok(MediaCleanupAdvanceSummary {
                    run: self.media_cleanup_required_run(run_id)?,
                    processed_files: rows.len(),
                    remaining_inventory_entries: self.media_cleanup_pending_hash_rows(run_id)?,
                });
            }
        }
        self.media_cleanup_build_duplicate_groups(run_id)?;
        Ok(MediaCleanupAdvanceSummary {
            run: self.media_cleanup_required_run(run_id)?,
            processed_files: 0,
            remaining_inventory_entries: 0,
        })
    }

    pub fn desktop_media_cleanup_groups(&self, run_id: &str) -> Result<Vec<MediaCleanupGroup>, String> {
        let statements = self.media_cleanup_read(GROUPS, run_id)?;
        let mut members: HashMap<String, Vec<MediaCleanupGroupMember>> = HashMap::new();
        for row in media_cleanup_rows(&statements, 0)? {
            let Some(group_id) = row["group_id"].as_str() else {
                continue;
            };
            members.entry(group_id.to_owned()).or_default().push(MediaCleanupGroupMember {
                path: media_cleanup_required_text(&row["path"], "path")?,
                library_item_id: media_cleanup_text(&row["library_item_id"]),
                media_id: media_cleanup_text(&row["media_id"]),
                state: media_cleanup_required_text(&row["state"], "state")?,
            });
        }
        let mut groups = Vec::new();
        for row in media_cleanup_rows(&statements, 1)? {
            let integer = |column: &str| media_cleanup_integer(&row[column], column);
            let group_id = media_cleanup_required_text(&row["group_id"], "group_id")?;
            let mut group_members = members.remove(&group_id).unwrap_or_default();
            group_members.sort_by(|left, right| left.path.cmp(&right.path));
            groups.push(MediaCleanupGroup {
                full_sha256: media_cleanup_required_text(&row["full_sha256"], "full_sha256")?,
                size_bytes: u64::try_from(integer("size_bytes")?).unwrap_or(0),
                member_count: usize::try_from(integer("member_count")?).unwrap_or(0),
                keeper_path: media_cleanup_required_text(&row["keeper_path"], "keeper_path")?,
                keeper_library_item_id: media_cleanup_text(&row["keeper_library_item_id"]),
                reclaimable_bytes: u64::try_from(integer("reclaimable_bytes")?).unwrap_or(0),
                decision: media_cleanup_required_text(&row["decision"], "decision")?,
                members: group_members,
                group_id,
            });
        }
        groups.sort_by(|left, right| {
            right
                .reclaimable_bytes
                .cmp(&left.reclaimable_bytes)
                .then_with(|| left.group_id.cmp(&right.group_id))
        });
        Ok(groups)
    }

    pub fn desktop_media_cleanup_variants(&self, run_id: &str) -> Result<Vec<MediaCleanupVariant>, String> {
        let statements = self.media_cleanup_read(VARIANTS, run_id)?;
        let mut variants = media_cleanup_rows(&statements, 0)?
            .iter()
            .map(|row| {
                Ok(MediaCleanupVariant {
                    variant_id: media_cleanup_required_text(&row["variant_id"], "variant_id")?,
                    service: media_cleanup_required_text(&row["service"], "service")?,
                    media_id: media_cleanup_required_text(&row["media_id"], "media_id")?,
                    member_paths: serde_json::from_str(&media_cleanup_required_text(
                        &row["member_paths_json"],
                        "member_paths_json",
                    )?)
                    .unwrap_or_default(),
                    evidence: serde_json::from_str(&media_cleanup_required_text(
                        &row["evidence_json"],
                        "evidence_json",
                    )?)
                    .unwrap_or(Value::Null),
                    status: media_cleanup_required_text(&row["status"], "status")?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        variants.sort_by(|left, right| {
            (left.service.as_str(), left.media_id.as_str(), left.variant_id.as_str())
                .cmp(&(right.service.as_str(), right.media_id.as_str(), right.variant_id.as_str()))
        });
        Ok(variants)
    }

    pub fn desktop_media_cleanup_group_decide(
        &self, paths: &AppPaths, run_id: &str, group_id: &str, decision: &str, keeper_path: Option<&str>,
    ) -> Result<MediaCleanupGroup, String> {
        if !matches!(decision, "approved" | "rejected" | "pending") {
            return Err(media_cleanup_refused(
                "cleanup decision must be approved, rejected, or pending",
            ));
        }
        {
            let _writer = self.lock_trial_work()?;
            let mut params = identifier_binding(run_id);
            params["group_id"] = media_cleanup_literal(group_id);
            let state = self.query(&media_cleanup_scripted(&[RUN_BINDING, DECISION_STATE]), params.clone())?;
            let stage = media_cleanup_rows(&state, 1)?
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| media_cleanup_refused("cleanup run not found"))?
                .to_owned();
            let wrong_stage = |stage: &str| {
                media_cleanup_refused(format!(
                    "cleanup decision requires review stage; current stage is {stage}"
                ))
            };
            if stage != "review" {
                return Err(wrong_stage(&stage));
            }
            let now = now_ms();
            let mut patch = json!({"decision": decision, "decision_at_ms": now, "updated_at_ms": now});
            if let Some(keeper) = keeper_path.map(str::trim).filter(|value| !value.is_empty()) {
                let mut members = media_cleanup_rows(&state, 0)?
                    .iter()
                    .map(|row| {
                        Ok((
                            media_cleanup_required_text(&row["path"], "path")?,
                            media_cleanup_text(&row["library_item_id"]),
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                members.sort();
                let candidate_paths = members.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>();
                let Some((stored_keeper, keeper_item_id)) = members
                    .into_iter()
                    .find(|(path, _)| paths_equivalent_with_aliases(paths, path, keeper))
                else {
                    return Err(media_cleanup_refused(format!(
                        "selected keeper is not a member of the duplicate group: selected={keeper}; members={}",
                        candidate_paths.join(" | ")
                    )));
                };
                patch["keeper_path"] = json!(stored_keeper);
                patch["keeper_library_item_id"] = json!(keeper_item_id);
            }
            bind_literal_text_fields(&mut patch)?;
            params["patch"] = patch;
            let receipt = self
                .query(&media_cleanup_transaction(DECISION_PUBLISH, false), params)?
                .pop()
                .ok_or_else(|| "Missing media cleanup publication receipt".to_string())?;
            if receipt["verdict"] != "ok" {
                return Err(match receipt["stage"].as_str() {
                    Some(stage) => wrong_stage(stage),
                    None => media_cleanup_refused("cleanup run not found"),
                });
            }
        }
        self.desktop_media_cleanup_groups(run_id)?
            .into_iter()
            .find(|group| group.group_id == group_id)
            .ok_or_else(|| media_cleanup_refused("cleanup group not found"))
    }
}

// ---------------------------------------------------------------------------------------------
// Quarantine, rollback and reconciliation apply.
//
// Each original SQLite write transaction (`begin_cleanup_apply_transaction`, the planned/applied
// journal writes, the attention invalidation) is one SurrealDB transaction sent while holding
// `SurrealTrial.writes`, the lock every job claim also takes. A transaction first re-proves the
// boundary, then checks every condition the original checked statement by statement, and writes
// only when all of them hold; its receipt names the first failed check so the original refusal
// text can be reported and journaled. Library and observation reads, hashing and file moves run
// outside the lock, where the original ran them outside its write transactions.
// ---------------------------------------------------------------------------------------------

/// A step hook for proof harnesses. The product never installs one, so every step runs as is.
/// A hook may fail a step (`Err`, reported as that step's failure) or end the process at a step
/// boundary to prove crash recovery.
pub type MediaCleanupFaultHook = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

static MEDIA_CLEANUP_FAULT_HOOK: Mutex<Option<MediaCleanupFaultHook>> = Mutex::new(None);

#[doc(hidden)]
pub fn set_media_cleanup_fault_hook(hook: Option<MediaCleanupFaultHook>) {
    *MEDIA_CLEANUP_FAULT_HOOK.lock().unwrap_or_else(PoisonError::into_inner) = hook;
}

fn media_cleanup_step(step: &str) -> Result<(), String> {
    let hook = MEDIA_CLEANUP_FAULT_HOOK.lock().unwrap_or_else(PoisonError::into_inner).clone();
    hook.map_or(Ok(()), |hook| hook(step))
}

/// One publication request, as the store would send it.
pub type MediaCleanupSend = Box<dyn FnOnce() -> Result<Value, String> + Send>;

/// A transport hook for proof harnesses: it receives each publication request and decides when
/// (or whether) it reaches the store and what the caller sees, so a harness can report a
/// transport error while the store commits before, during or after the caller's recovery.
/// The product never installs one.
pub type MediaCleanupSendHook = Arc<dyn Fn(&str, MediaCleanupSend) -> Result<Value, String> + Send + Sync>;

static MEDIA_CLEANUP_SEND_HOOK: Mutex<Option<MediaCleanupSendHook>> = Mutex::new(None);

#[doc(hidden)]
pub fn set_media_cleanup_send_hook(hook: Option<MediaCleanupSendHook>) {
    *MEDIA_CLEANUP_SEND_HOOK.lock().unwrap_or_else(PoisonError::into_inner) = hook;
}

/// Waits before each fence attempt after a failed publication request (about 16 s in total).
const MEDIA_CLEANUP_FENCE_WAITS_MS: [u64; 7] = [0, 250, 500, 1_000, 2_000, 4_000, 8_000];

/// Settles a publication whose request failed. A failed request can still commit on the server
/// (the client gives up after 20 s), so one read-back is never proof. Every publication stamps
/// its journal row with its nonce and refuses to run once the row carries that nonce as a fence;
/// this transaction sets the fence unless the stamp is already there. Both write the journal
/// row, so a publication still in flight fails its commit with a write conflict. Once this
/// commits, the publication's outcome is final: `published` says whether it committed.
const FENCE: &str = r#"
BEGIN TRANSACTION;
LET $journal = type::record($table, $key);
LET $present = $journal.id != NONE;
LET $published = ($journal.media_cleanup_published ?? NONE) = $fence;
IF $present AND $published = false {
    UPDATE $journal SET media_cleanup_fence = $fence RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { published: $published, present: $present };
"#;

const MUTATION_HELPERS: &str = r#"
LET $ref = |$binding| IF $binding.uuid_reference { $binding.bound } ELSE { string::slice($binding.bound, 1) };
LET $text = |$value| IF $value = NONE OR $value = NULL { NULL } ELSE { string::slice($value, 1) };
LET $snapshot_holds = |$key, $snapshot| {
    LET $row = type::record('media_cleanup_file', $key);
    RETURN $row.run_id = $run AND $row.path = $text($snapshot.path)
        AND $row.size_bytes = $snapshot.size_bytes AND $row.modified_ms = $snapshot.modified_ms
        AND ($row.file_identity ?? NULL) = $text($snapshot.file_identity) AND $row.state = $text($snapshot.state);
};
LET $identity_record = |$entry| type::record('media_source_identity',
    string::concat(string::slice($entry.service, 1), '__', string::slice($entry.media_id, 1)));
"#;

/// `ensure_cleanup_apply_boundary`: the global queue stays paused and no job of any type runs.
const BOUNDARY: &str = r#"
LET $queue_paused = meta:jobs_queue_paused.value = '1';
LET $running_jobs = array::len(SELECT VALUE vv_id FROM job WHERE status = 'running');
LET $boundary = IF $queue_paused = false { 'paused' } ELSE IF $running_jobs != 0 { 'running' } ELSE { 'ok' };
"#;

const BOUNDARY_RECEIPT: &str = "RETURN { verdict: $boundary, running_jobs: $running_jobs };";

const APPLY_STATE: &str = r#"
LET $found = SELECT stage, quarantine_root FROM media_cleanup_run WHERE vv_id = $run LIMIT 1;
RETURN { verdict: $boundary, running_jobs: $running_jobs, run: $found[0] ?? NULL };
"#;

const FILE_SNAPSHOTS: &str = "SELECT run_id, path, size_bytes, modified_ms, file_identity, state \
    FROM $keys.map(|$key| type::record('media_cleanup_file', $key));";

const LIBRARY_ITEM_PATHS: &str = "SELECT vv_id, media_path FROM $items.map(|$item| type::record('library_item', \
    IF $item.uuid_reference { $item.bound } ELSE { string::slice($item.bound, 1) }));";

const ITEM_IDENTITIES: &str = r#"
LET $ids = $items.map(|$item| IF $item.uuid_reference { $item.bound } ELSE { string::slice($item.bound, 1) });
SELECT service, media_id, library_item_id FROM media_source_identity WHERE library_item_id IN $ids;
"#;

const OPEN_ACTIONS: &str = "SELECT vv_id AS id, source_path, quarantine_path, keeper_path, keeper_library_item_id, \
    source_library_item_id, relinked_media_ids_json, size_bytes, full_sha256, created_at_ms \
    FROM media_cleanup_action WHERE run_id = $run AND status IN ['planned', 'applied', 'attention'];";

const APPLIED_RELINKS: &str = "SELECT candidate_id, physical_path, library_item_id, library_path \
    FROM media_cleanup_reconciliation_candidate WHERE run_id = $run AND disposition = 'applied' \
    AND library_item_id != NONE AND library_item_id != NULL;";

/// `persist_media_path_observation_invalidation` (`INSERT ... ON CONFLICT(path) DO UPDATE`) for
/// every observation of each path, whatever its record key (migration hash, raw path or random).
/// The table scan stays at top level; a path with no observation gets the migration-hash key.
const OBSERVATION_SCAN: &str = r#"
LET $observation_paths = $observations.map(|$entry| string::slice($entry.path, 1));
LET $observed = SELECT id, path FROM media_availability_observation WHERE path IN $observation_paths;
"#;

const OBSERVATION_INVALIDATE: &str = r#"
    UPDATE $observed.id SET invalidated_at_ms = $now, next_refresh_at_ms = 0 RETURN NONE;
    FOR $entry IN $observations {
        IF string::slice($entry.path, 1) NOT IN $observed.path {
            CREATE type::record('media_availability_observation', $entry.key) SET path = string::slice($entry.path, 1),
                state = 'unreachable', observed_at_ms = 0, source = 'invalidated', duration_ms = 0,
                next_refresh_at_ms = 0, invalidated_at_ms = $now RETURN NONE;
        };
    };
"#;

/// The SQLite `trg_library_item_youtube_candidate_update` trigger on a `media_path` rewrite; rows
/// without the migrated flag keep none and are classified at read time.
const CANDIDATE_FLAG: &str = "youtube_video_candidate = IF youtube_video_candidate = NONE { NONE } \
    ELSE IF (string::matches(source_uri ?? '', '(?i-u:youtube[.]com|youtu[.]be)') \
        OR string::matches(source_type ?? '', '(?i-u:youtube)')) \
    AND ((width != NONE AND width != NULL) OR (height != NONE AND height != NULL) \
        OR (video_codec != NONE AND video_codec != NULL) \
        OR string::matches($new_media_path, '(?i-u:[.](mp4|mkv|webm|mov))$')) { 1 } ELSE { 0 }";

const APPLY_PLAN: &str = r#"
LET $changed_items = $source_items.filter(|$entry|
    type::record('library_item', $ref($entry.item)).media_path != string::slice($entry.path, 1));
LET $verdict = IF $boundary != 'ok' { $boundary }
    ELSE IF $snapshot_holds($source_key, $source_snapshot) = false { 'source_snapshot' }
    ELSE IF $snapshot_holds($keeper_key, $keeper_snapshot) = false { 'keeper_snapshot' }
    ELSE IF array::len($changed_items) != 0 { 'source_item' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    CREATE type::record('media_cleanup_action', $action_key) CONTENT $decode($action) RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { verdict: $verdict, running_jobs: $running_jobs, item: $changed_items[0].index ?? NONE };
"#;

const APPLY_PUBLISH: &str = r#"
LET $action_record = type::record('media_cleanup_action', $action_key);
LET $planned = $action_record.run_id = $run AND $action_record.status = 'planned';
LET $keeper_path = string::slice($literal_keeper_path, 1);
LET $moved_items = $source_items.filter(|$entry|
    type::record('library_item', $ref($entry.item)).media_path != string::slice($entry.path, 1));
LET $changed_identities = IF $keeper = NULL { [] } ELSE { $identities.filter(|$entry| {
    LET $record = $identity_record($entry);
    RETURN ($record.service = string::slice($entry.service, 1) AND $record.media_id = string::slice($entry.media_id, 1)
        AND $record.library_item_id = $ref($entry.source)) = false;
}) };
@observation_scan
LET $verdict = IF $boundary != 'ok' { $boundary }
    ELSE IF ($action_record.media_cleanup_fence ?? NONE) = $fence { 'fenced' }
    ELSE IF $planned = false { 'planned' }
    ELSE IF array::len($moved_items) != 0 { 'source_item' }
    ELSE IF array::len($changed_identities) != 0 { 'identity' }
    ELSE IF $snapshot_holds($source_key, $source_snapshot) = false { 'file' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    LET $new_media_path = $keeper_path;
    FOR $entry IN $source_items {
        UPDATE type::record('library_item', $ref($entry.item)) SET media_path = $new_media_path,
            @candidate_flag RETURN NONE;
    };
    IF $keeper != NULL {
        FOR $entry IN $identities {
            LET $record = $identity_record($entry);
            UPDATE $record SET library_item_id = $ref($keeper), repair_state = 'ready', updated_at_ms = $now RETURN NONE;
        };
    };
    UPDATE type::record('media_cleanup_file', $source_key) SET state = 'quarantined', updated_at_ms = $now RETURN NONE;
    UPDATE $action_record SET status = 'applied', applied_at_ms = $now, updated_at_ms = $now,
        media_cleanup_published = $fence RETURN NONE;
@observation_invalidate
};
COMMIT TRANSACTION;
RETURN { verdict: $verdict, running_jobs: $running_jobs, item: $moved_items[0].index ?? NONE,
    identity: $changed_identities[0].index ?? NONE };
"#;

const ROLLBACK_PUBLISH: &str = r#"
LET $action_record = type::record('media_cleanup_action', $action_key);
LET $changed_items = $items.filter(|$entry| string::slice($entry.current, 1) != string::slice($entry.original, 1)
    AND type::record('library_item', $ref($entry.item)).media_path != string::slice($entry.current, 1));
LET $identity_states = IF $keeper = NULL { [] } ELSE { $identities.map(|$entry| {
    LET $record = $identity_record($entry);
    LET $owner = IF $record.service = string::slice($entry.service, 1)
        AND $record.media_id = string::slice($entry.media_id, 1) { $record.library_item_id } ELSE { NONE };
    RETURN object::extend($entry, { relink: $owner = $ref($keeper), restored: $owner = $ref($entry.source) });
}) };
LET $changed_identities = $identity_states.filter(|$entry| $entry.relink = false AND $entry.restored = false);
LET $file_record = type::record('media_cleanup_file', $file_key);
LET $file_present = $file_record.run_id = $run AND $file_record.path = string::slice($literal_file_path, 1);
LET $action_open = $action_record.run_id = $run AND $action_record.status IN ['planned', 'applied', 'attention'];
@observation_scan
LET $verdict = IF $boundary != 'ok' { $boundary }
    ELSE IF ($action_record.media_cleanup_fence ?? NONE) = $fence { 'fenced' }
    ELSE IF array::len($changed_items) != 0 { 'source_item' }
    ELSE IF array::len($changed_identities) != 0 { 'identity' }
    ELSE IF $file_present = false { 'file' }
    ELSE IF $action_open = false { 'action' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    FOR $entry IN $items {
        IF string::slice($entry.current, 1) != string::slice($entry.original, 1) {
            LET $new_media_path = string::slice($entry.original, 1);
            UPDATE type::record('library_item', $ref($entry.item)) SET media_path = $new_media_path,
                @candidate_flag RETURN NONE;
        };
    };
    FOR $entry IN $identity_states {
        IF $entry.relink {
            LET $record = $identity_record($entry);
            UPDATE $record SET library_item_id = $ref($entry.source), updated_at_ms = $now RETURN NONE;
        };
    };
    UPDATE $file_record SET state = 'fully_hashed', updated_at_ms = $now RETURN NONE;
    UPDATE $action_record SET status = 'rolled_back', rolled_back_at_ms = $now, updated_at_ms = $now,
        media_cleanup_published = $fence RETURN NONE;
@observation_invalidate
};
COMMIT TRANSACTION;
RETURN { verdict: $verdict, running_jobs: $running_jobs, item: $changed_items[0].index ?? NONE,
    identity: $changed_identities[0].index ?? NONE };
"#;

const RELINK_PUBLISH: &str = r#"
LET $item_record = type::record('library_item', $ref($item));
LET $current_path = $item_record.media_path;
LET $old_path = string::slice($literal_old_path, 1);
LET $physical_path = string::slice($literal_physical_path, 1);
LET $candidate_record = type::record('media_cleanup_reconciliation_candidate', $candidate_key);
@observation_scan
LET $verdict = IF $boundary != 'ok' { $boundary }
    ELSE IF ($candidate_record.media_cleanup_fence ?? NONE) = $fence { 'fenced' }
    ELSE IF $candidate_record.run_id != $run { 'candidate' }
    ELSE IF $snapshot_holds($file_key, $snapshot) = false { 'snapshot' }
    ELSE IF $current_path = NONE OR $current_path = NULL { 'missing' }
    ELSE IF $current_path != $old_path { 'changed' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    LET $new_media_path = $physical_path;
    UPDATE $item_record SET media_path = $new_media_path, @candidate_flag RETURN NONE;
    UPDATE type::record('media_cleanup_file', $file_key) SET library_item_id = $ref($item), updated_at_ms = $now
        WHERE run_id = $run RETURN NONE;
@observation_invalidate
    UPDATE $candidate_record SET disposition = 'applied', destination_library_item_id = $ref($item),
        applied_at_ms = $now, error = NULL, updated_at_ms = $now
        WHERE run_id = $run AND disposition = 'deterministic_relink' RETURN NONE;
    UPDATE $candidate_record SET media_cleanup_published = $fence RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { verdict: $verdict, running_jobs: $running_jobs, current: $current_path };
"#;

const INDEX_PUBLISH: &str = r#"
LET $canonical = string::slice($literal_canonical_path, 1);
LET $lower = string::lowercase($canonical);
LET $exact = SELECT vv_id, <string> vv_id AS sort_key FROM library_item
    WHERE media_path.?.lowercase() = $lower AND media_path = $canonical ORDER BY sort_key ASC LIMIT 1;
LET $existing = $exact[0].vv_id ?? NONE;
LET $candidate_record = type::record('media_cleanup_reconciliation_candidate', $candidate_key);
LET $verdict = IF $boundary != 'ok' { $boundary }
    ELSE IF ($candidate_record.media_cleanup_fence ?? NONE) = $fence { 'fenced' }
    ELSE IF $candidate_record.run_id != $run { 'candidate' }
    ELSE IF $snapshot_holds($file_key, $snapshot) = false { 'snapshot' }
    ELSE IF $existing = NONE AND $new_item = NULL { 'prepared' }
    ELSE { 'ok' };
LET $item_id = IF $existing != NONE { $existing } ELSE IF $new_item != NULL { $ref($new_binding) } ELSE { NONE };
IF $verdict = 'ok' {
    IF $existing = NONE {
        LET $default_library = (SELECT VALUE vv_id FROM video_library WHERE kind = 'default' LIMIT 1)[0] ?? NULL;
        CREATE type::record('library_item', $item_id)
            CONTENT object::extend($decode($new_item), { library_id: $default_library }) RETURN NONE;
    };
    UPDATE type::record('media_cleanup_file', $file_key) SET library_item_id = $item_id, updated_at_ms = $now
        WHERE run_id = $run RETURN NONE;
    UPDATE $candidate_record SET disposition = 'applied', destination_library_item_id = $item_id,
        applied_at_ms = $now, error = NULL, updated_at_ms = $now
        WHERE run_id = $run AND disposition = 'index_new' RETURN NONE;
    UPDATE $candidate_record SET media_cleanup_published = $fence RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { verdict: $verdict, running_jobs: $running_jobs,
    item_id: IF $item_id = NONE { NONE } ELSE { <string> $item_id } };
"#;

const RELINK_ROLLBACK_PUBLISH: &str = r#"
LET $item_record = type::record('library_item', $ref($item));
LET $still_current = $item_record.media_path;
LET $current = string::slice($literal_current, 1);
LET $original = string::slice($literal_original, 1);
LET $candidate_record = type::record('media_cleanup_reconciliation_candidate', $candidate_key);
@observation_scan
LET $verdict = IF $boundary != 'ok' { $boundary }
    ELSE IF ($candidate_record.media_cleanup_fence ?? NONE) = $fence { 'fenced' }
    ELSE IF $candidate_record.run_id != $run { 'candidate' }
    ELSE IF $still_current = NONE OR $still_current = NULL { 'missing' }
    ELSE IF $still_current != $current { 'changed' }
    ELSE { 'ok' };
IF $verdict = 'ok' {
    IF $current != $original {
        LET $new_media_path = $original;
        UPDATE $item_record SET media_path = $new_media_path, @candidate_flag RETURN NONE;
    };
@observation_invalidate
    UPDATE $candidate_record SET disposition = 'rolled_back', error = NULL, updated_at_ms = $now
        WHERE run_id = $run AND disposition = 'applied' RETURN NONE;
    UPDATE $candidate_record SET media_cleanup_published = $fence RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { verdict: $verdict, running_jobs: $running_jobs };
"#;

/// The independent attention-path transaction (`unchecked_transaction`, no boundary check).
const INVALIDATE_ONLY: &str = r#"
@observation_scan
LET $verdict = 'ok';
IF $verdict = 'ok' {
@observation_invalidate
};
COMMIT TRANSACTION;
RETURN { verdict: $verdict };
"#;

const APPLY_FINISH: &str = r#"
IF $boundary = 'ok' {
    UPDATE media_cleanup_run SET status = $status, stage = 'quarantine', updated_at_ms = $now WHERE vv_id = $run RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { verdict: $boundary, running_jobs: $running_jobs };
"#;

const ROLLBACK_FINISH: &str = r#"
IF $boundary = 'ok' {
    UPDATE media_cleanup_run SET status = $status, stage = 'rollback', updated_at_ms = $now WHERE vv_id = $run RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { verdict: $boundary, running_jobs: $running_jobs };
"#;

const RECONCILIATION_FINISH: &str = r#"
IF $boundary = 'ok' {
    UPDATE media_cleanup_run SET stage = IF $failed = 0 { 'hashing' } ELSE { 'reconciliation' },
        status = IF $failed = 0 { 'running' } ELSE { 'attention' }, updated_at_ms = $now
        WHERE vv_id = $run RETURN NONE;
};
COMMIT TRANSACTION;
RETURN { verdict: $boundary, running_jobs: $running_jobs };
"#;

/// The failed/attention journal write after a failed apply. It only lands while the action is
/// still planned, so a publication that committed late is never overwritten.
const ACTION_FAILED: &str = "UPDATE type::record('media_cleanup_action', $action_key) SET status = $status, \
    error = string::slice($error, 1), updated_at_ms = $now WHERE run_id = $run AND status = 'planned' RETURN NONE;";

/// A failed rollback's attention mark. It never reopens an action a rollback finished, even one
/// whose publication committed after its request had failed.
const ACTION_ATTENTION: &str = "UPDATE type::record('media_cleanup_action', $action_key) SET status = 'attention', \
    error = string::slice($error, 1), updated_at_ms = $now \
    WHERE run_id = $run AND status IN ['planned', 'applied', 'attention'] RETURN NONE;";

const CANDIDATE_ERROR: &str = "UPDATE type::record('media_cleanup_reconciliation_candidate', $candidate_key) \
    SET error = string::slice($error, 1), updated_at_ms = $now WHERE run_id = $run AND disposition = $disposition \
    RETURN NONE;";

const CANDIDATE_ROLLBACK_ATTENTION: &str = "UPDATE type::record('media_cleanup_reconciliation_candidate', $candidate_key) \
    SET disposition = 'rollback_attention', error = string::slice($error, 1), updated_at_ms = $now \
    WHERE run_id = $run AND disposition = 'applied' RETURN NONE;";

fn media_cleanup_mutation(body: &str) -> String {
    let body = body
        .replace("@candidate_flag", CANDIDATE_FLAG)
        .replace("@observation_scan", OBSERVATION_SCAN)
        .replace("@observation_invalidate", OBSERVATION_INVALIDATE);
    media_cleanup_scripted(&["BEGIN TRANSACTION;\n", RUN_BINDING, DECODE, MUTATION_HELPERS, BOUNDARY, &body])
}

fn media_cleanup_boundary_refusal(receipt: &Value) -> Option<String> {
    match receipt["verdict"].as_str() {
        Some("paused") => Some(media_cleanup_refused(
            "media cleanup mutation requires the global queue to remain paused",
        )),
        Some("running") => Some(media_cleanup_refused(format!(
            "media cleanup mutation requires zero running jobs; found {}",
            receipt["running_jobs"].as_i64().unwrap_or(0)
        ))),
        _ => None,
    }
}

/// The text a failed `query_row` gave in the original (`QueryReturnedNoRows`).
fn media_cleanup_no_rows() -> String {
    "database error: Query returned no rows".to_string()
}

/// The text a NULL in a required text column gave in the original (`InvalidColumnType`).
fn media_cleanup_null_column(index: usize, name: &str) -> String {
    format!("database error: Invalid column type Null at index: {index}, name: {name}")
}

/// `persist_media_path_observation_rewrite_invalidation` for each `(old, new)` pair: the old path,
/// and the new path unless it differs only by ASCII case.
fn media_cleanup_observations(pairs: &[(String, String)]) -> Result<Value, String> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for (old, new) in pairs {
        let mut targets = vec![old];
        if !old.eq_ignore_ascii_case(new) {
            targets.push(new);
        }
        for path in targets {
            if seen.insert(path.clone()) {
                entries.push(json!({"path": media_cleanup_literal(path), "key": localization_record_key(&[path])?}));
            }
        }
    }
    Ok(Value::Array(entries))
}

fn media_cleanup_forget_observations(pairs: &[(String, String)]) {
    for (old, new) in pairs {
        library::invalidate_media_path_observation_rewrite_memory(old, new);
    }
}

/// Copy, rehearsal and proof profiles act only on files inside the profile, as the rest of the
/// SurrealDB build does; the installed profile moves the library's own files like the original.
fn media_cleanup_profile_allows(paths: &AppPaths, path: &Path) -> Result<(), String> {
    if !self_contained_profile(paths) {
        return Ok(());
    }
    let refusal = || {
        media_cleanup_refused(format!(
            "media cleanup in an isolated profile only moves files inside the profile: {}",
            path.to_string_lossy()
        ))
    };
    if path.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir)) {
        return Err(refusal());
    }
    let root = profile_root(paths)?;
    let mut probe = Some(path);
    while let Some(candidate) = probe {
        if let Ok(canonical) = candidate.canonicalize() {
            return if strip_profile_prefix(&canonical, &root).is_some() { Ok(()) } else { Err(refusal()) };
        }
        probe = candidate.parent();
    }
    Err(refusal())
}

#[derive(Clone)]
struct MediaCleanupSnapshot {
    size_bytes: i64,
    modified_ms: i64,
    file_identity: Option<String>,
    state: String,
}

impl MediaCleanupSnapshot {
    fn binding(&self, path: &str) -> Value {
        json!({
            "path": media_cleanup_literal(path), "size_bytes": self.size_bytes, "modified_ms": self.modified_ms,
            "file_identity": self.file_identity.as_deref().map(media_cleanup_literal),
            "state": media_cleanup_literal(&self.state),
        })
    }
}

/// `verify_inventoried_file_unchanged`: the filesystem half of the inventory CAS.
fn media_cleanup_verify_unchanged(path: &str, snapshot: &MediaCleanupSnapshot) -> Result<(), String> {
    let expected_identity = snapshot.file_identity.as_deref().ok_or_else(|| {
        media_cleanup_refused(format!(
            "cleanup inventory has no filesystem identity for {path}; start a new inventory before applying"
        ))
    })?;
    let metadata = std::fs::symlink_metadata(path).map_err(media_cleanup_engine_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() == 0 {
        return Err(media_cleanup_refused(format!(
            "cleanup target is not a non-empty regular file: {path}"
        )));
    }
    let current_identity = native_file_identity(Path::new(path)).map_err(media_cleanup_engine_error)?;
    if snapshot.size_bytes != i64::try_from(metadata.len()).unwrap_or(i64::MAX)
        || snapshot.modified_ms != modified_ms(&metadata)
        || expected_identity != current_identity
    {
        return Err(media_cleanup_refused(format!("cleanup target changed after inventory: {path}")));
    }
    Ok(())
}

/// Every library item (id order) with its stored path, read once per action.
struct MediaCleanupLibrary {
    items: Vec<(String, String)>,
    by_id: HashMap<String, usize>,
}

impl MediaCleanupLibrary {
    fn path_of(&self, item_id: &str) -> Option<&str> {
        self.by_id.get(item_id).map(|index| self.items[*index].1.as_str())
    }

    /// `library_items_for_media_path`: every item whose path is the same file, aliases resolved.
    fn items_for_path(&self, paths: &AppPaths, media_path: &str) -> Vec<CleanupLibraryPathJournal> {
        self.items
            .iter()
            .filter(|(_, path)| paths_equivalent_with_aliases(paths, path, media_path))
            .map(|(id, path)| CleanupLibraryPathJournal {
                library_item_id: id.clone(),
                original_media_path: path.clone(),
            })
            .collect()
    }
}

struct MediaCleanupOpenAction {
    id: String,
    source_path: String,
    quarantine_path: String,
    keeper_path: String,
    keeper_library_item_id: Option<String>,
    source_library_item_id: Option<String>,
    relinked_media_ids_json: String,
    size_bytes: i64,
    full_sha256: String,
    created_at_ms: i64,
}

/// A publication that did not report success.
enum MediaCleanupUnpublished {
    /// Certainly not committed: a verdict refusal, a fenced request or a simulated failure.
    RolledBack(String),
    /// The request failed and no fence could settle it: files stay where they are.
    Unknown(String),
}

impl MediaCleanupUnpublished {
    fn text(self) -> String {
        match self {
            Self::RolledBack(error) | Self::Unknown(error) => error,
        }
    }
}

/// `INSERT INTO library_item` of `insert_library_item`, with the column defaults and the
/// `youtube_video_candidate` value its insert trigger computes.
fn media_cleanup_new_library_row(item: &library::LibraryItem) -> Result<Value, String> {
    let origin = if item.source_type == "url_direct" { "voxvulgi_download" } else { "local_import" };
    let source_uri = item.source_uri.to_ascii_lowercase();
    let media_path = item.media_path.to_ascii_lowercase();
    let youtube_source = source_uri.contains("youtube.com")
        || source_uri.contains("youtu.be")
        || item.source_type.to_ascii_lowercase().contains("youtube");
    let video = item.width.is_some()
        || item.height.is_some()
        || item.video_codec.is_some()
        || [".mp4", ".mkv", ".webm", ".mov"].iter().any(|extension| media_path.ends_with(extension));
    let mut row = json!({
        "vv_id": item.id, "created_at_ms": item.created_at_ms, "source_type": item.source_type,
        "source_uri": item.source_uri, "title": item.title, "media_path": item.media_path,
        "duration_ms": item.duration_ms, "width": item.width, "height": item.height,
        "container": item.container, "video_codec": item.video_codec, "audio_codec": item.audio_codec,
        "thumbnail_path": item.thumbnail_path, "origin": origin, "file_status": "available",
        "file_status_changed_at_ms": null, "file_status_change_source": null, "file_delete_method": null,
        "file_redownload_authorized_job_id": null,
        "youtube_video_candidate": i64::from(youtube_source && video),
    });
    bind_literal_text_fields(&mut row)?;
    Ok(row)
}

impl SurrealTrial {
    fn media_cleanup_check_boundary(&self) -> Result<(), String> {
        let receipt = self
            .query(&media_cleanup_scripted(&[BOUNDARY, BOUNDARY_RECEIPT]), json!({}))?
            .pop()
            .ok_or_else(|| "Missing media cleanup boundary receipt".to_string())?;
        media_cleanup_boundary_refusal(&receipt).map_or(Ok(()), Err)
    }

    /// Runs one mutation transaction; the caller holds the writer lock.
    fn media_cleanup_mutate(&self, body: &str, run_id: &str, mut params: Value) -> Result<Value, String> {
        let binding = identifier_binding(run_id);
        params["bound"] = binding["bound"].clone();
        params["uuid_reference"] = binding["uuid_reference"].clone();
        if params.get("now").is_none() {
            params["now"] = json!(now_ms());
        }
        self.query(&media_cleanup_mutation(body), params)?
            .pop()
            .ok_or_else(|| "Missing media cleanup receipt".to_string())
    }

    fn media_cleanup_journal(&self, sql: &str, run_id: &str, mut params: Value) -> Result<(), String> {
        let binding = identifier_binding(run_id);
        params["bound"] = binding["bound"].clone();
        params["uuid_reference"] = binding["uuid_reference"].clone();
        params["now"] = json!(now_ms());
        let _writer = self.lock_trial_work()?;
        self.query(&media_cleanup_scripted(&[RUN_BINDING, sql]), params).map(|_| ())
    }

    fn media_cleanup_finish(&self, run_id: &str, body: &str, params: Value) -> Result<(), String> {
        let receipt = {
            let _writer = self.lock_trial_work()?;
            self.media_cleanup_mutate(body, run_id, params)?
        };
        media_cleanup_boundary_refusal(&receipt).map_or(Ok(()), Err)
    }

    /// Sends one publication; a harness may intercept it (`set_media_cleanup_send_hook`).
    fn media_cleanup_publish(&self, step: &str, body: &str, run_id: &str, params: Value) -> Result<Value, String> {
        let hook = MEDIA_CLEANUP_SEND_HOOK.lock().unwrap_or_else(PoisonError::into_inner).clone();
        match hook {
            None => self.media_cleanup_mutate(body, run_id, params),
            Some(hook) => {
                let store = self.clone();
                let (body, run_id) = (body.to_owned(), run_id.to_owned());
                hook(step, Box::new(move || store.media_cleanup_mutate(&body, &run_id, params)))
            }
        }
    }

    /// After a failed publication request, fences its journal row (see `FENCE`) until the
    /// outcome is final: `Ok(true)` when the publication committed, `Ok(false)` when it never
    /// can. Retries for a bounded time; if no fence lands, the outcome stays unknown.
    fn media_cleanup_settle(
        &self, error: &str, table: &str, key: &str, fence: &str,
    ) -> Result<bool, MediaCleanupUnpublished> {
        let mut last_error = String::new();
        for wait_ms in MEDIA_CLEANUP_FENCE_WAITS_MS {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            let attempt = media_cleanup_step("fence")
                .and_then(|()| self.query(FENCE, json!({"table": table, "key": key, "fence": fence})));
            match attempt {
                Ok(statements) => {
                    let receipt = statements.last().cloned().unwrap_or(Value::Null);
                    if receipt["published"].is_boolean() {
                        return Ok(receipt["published"] == true);
                    }
                    last_error = "Missing media cleanup fence receipt".to_string();
                }
                Err(fence_error) => last_error = fence_error,
            }
        }
        Err(MediaCleanupUnpublished::Unknown(format!(
            "{error}; the publication outcome is still unknown after {} fence attempts ({last_error}); \
             the files were left where they are: re-run rollback",
            MEDIA_CLEANUP_FENCE_WAITS_MS.len()
        )))
    }

    /// Runs a publication under the writer lock and settles a failed request outside it.
    fn media_cleanup_publish_settled(
        &self, step: &str, body: &str, run_id: &str, mut params: Value, table: &str, key: &str,
    ) -> Result<Value, MediaCleanupUnpublished> {
        let fence = format!("fence_{}", Uuid::new_v4().simple());
        params["fence"] = json!(fence);
        let sent = {
            let _writer = self.lock_trial_work().map_err(MediaCleanupUnpublished::RolledBack)?;
            media_cleanup_step(step).map_err(MediaCleanupUnpublished::RolledBack)?;
            self.media_cleanup_publish(step, body, run_id, params)
        };
        match sent {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                if self.media_cleanup_settle(&error, table, key, &fence)? {
                    Ok(json!({"verdict": "ok"}))
                } else {
                    Err(MediaCleanupUnpublished::RolledBack(error))
                }
            }
        }
    }

    fn media_cleanup_invalidate(&self, run_id: &str, pairs: &[(String, String)], step: &str) -> Result<(), String> {
        {
            let _writer = self.lock_trial_work()?;
            media_cleanup_step(step)?;
            self.media_cleanup_mutate(
                INVALIDATE_ONLY,
                run_id,
                json!({"observations": media_cleanup_observations(pairs)?}),
            )?;
        }
        media_cleanup_forget_observations(pairs);
        Ok(())
    }

    fn media_cleanup_snapshots(
        &self, run_id: &str, file_paths: &[&str],
    ) -> Result<Vec<Option<MediaCleanupSnapshot>>, String> {
        let keys = file_paths
            .iter()
            .map(|path| media_cleanup_file_key(run_id, path))
            .collect::<Result<Vec<_>, _>>()?;
        let statements = self.query(FILE_SNAPSHOTS, json!({"keys": keys}))?;
        let rows = media_cleanup_rows(&statements, 0)?;
        file_paths
            .iter()
            .map(|path| {
                rows.iter()
                    .find(|row| row["run_id"].as_str() == Some(run_id) && row["path"].as_str() == Some(path))
                    .map(|row| {
                        Ok(MediaCleanupSnapshot {
                            size_bytes: media_cleanup_integer(&row["size_bytes"], "size_bytes")?,
                            modified_ms: media_cleanup_integer(&row["modified_ms"], "modified_ms")?,
                            file_identity: media_cleanup_text(&row["file_identity"]),
                            state: media_cleanup_required_text(&row["state"], "state")?,
                        })
                    })
                    .transpose()
            })
            .collect()
    }

    fn media_cleanup_library(&self) -> Result<MediaCleanupLibrary, String> {
        let statements =
            self.query_with_response_limit(LIBRARY_PATHS, json!({}), MEDIA_CLEANUP_SCAN_RESPONSE_BYTES)?;
        let mut items = media_cleanup_rows(&statements, 0)?
            .iter()
            .map(|row| {
                Ok((
                    media_cleanup_required_text(&row[0], "library item id")?,
                    media_cleanup_required_text(&row[1], "library media path")?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        items.sort_by(|left, right| left.0.cmp(&right.0));
        let by_id = items.iter().enumerate().map(|(index, (id, _))| (id.clone(), index)).collect();
        Ok(MediaCleanupLibrary { items, by_id })
    }

    fn media_cleanup_item_paths(&self, item_ids: &[&str]) -> Result<HashMap<String, String>, String> {
        let items = item_ids.iter().map(|id| identifier_binding(id)).collect::<Vec<_>>();
        let statements = self.query(LIBRARY_ITEM_PATHS, json!({"items": items}))?;
        let mut out = HashMap::new();
        for row in media_cleanup_rows(&statements, 0)? {
            if let (Some(id), Some(path)) = (row["vv_id"].as_str(), row["media_path"].as_str()) {
                out.insert(id.to_owned(), path.to_owned());
            }
        }
        Ok(out)
    }

    /// `identities_for_library_items`: each item's identities ordered by service and media id.
    fn media_cleanup_item_identities(
        &self, items: &[CleanupLibraryPathJournal],
    ) -> Result<Vec<CleanupIdentityRelinkJournal>, String> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let bindings = items.iter().map(|item| identifier_binding(&item.library_item_id)).collect::<Vec<_>>();
        let statements = self.query(ITEM_IDENTITIES, json!({"items": bindings}))?;
        let rows = media_cleanup_rows(&statements, 0)?;
        let mut identities = Vec::new();
        for item in items {
            let mut owned = rows
                .iter()
                .filter(|row| row["library_item_id"].as_str() == Some(item.library_item_id.as_str()))
                .map(|row| {
                    Ok((
                        media_cleanup_required_text(&row["service"], "service")?,
                        media_cleanup_required_text(&row["media_id"], "media_id")?,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?;
            owned.sort();
            identities.extend(owned.into_iter().map(|(service, media_id)| CleanupIdentityRelinkJournal {
                service,
                media_id,
                source_library_item_id: item.library_item_id.clone(),
            }));
        }
        Ok(identities)
    }

    /// `apply_approved_groups`: quarantines every non-keeper member of each approved group.
    pub fn desktop_media_cleanup_apply(
        &self, paths: &AppPaths, run_id: &str,
    ) -> Result<MediaCleanupApplySummary, String> {
        let state = self
            .media_cleanup_read(&media_cleanup_scripted(&[BOUNDARY, APPLY_STATE]), run_id)?
            .pop()
            .ok_or_else(|| "Missing media cleanup run state".to_string())?;
        if let Some(refusal) = media_cleanup_boundary_refusal(&state) {
            return Err(refusal);
        }
        let stage = state["run"]["stage"]
            .as_str()
            .ok_or_else(|| media_cleanup_refused("cleanup run not found"))?;
        if stage != "review" && stage != "rollback" {
            return Err(media_cleanup_refused(format!(
                "cleanup quarantine requires review stage; current stage is {stage}"
            )));
        }
        let quarantine_root = state["run"]["quarantine_root"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| media_cleanup_refused("choose a quarantine folder before applying cleanup"))?;
        media_cleanup_profile_allows(paths, Path::new(&quarantine_root))?;
        let groups = self
            .desktop_media_cleanup_groups(run_id)?
            .into_iter()
            .filter(|group| group.decision == "approved")
            .collect::<Vec<_>>();
        if groups.is_empty() {
            return Err(media_cleanup_refused(
                "approve at least one exact duplicate group before quarantine",
            ));
        }
        let mut summary = MediaCleanupApplySummary {
            run_id: run_id.to_string(),
            approved_groups: groups.len(),
            applied_actions: 0,
            failed_actions: 0,
            bytes_quarantined: 0,
        };
        for group in &groups {
            for member in group.members.iter().filter(|member| member.path != group.keeper_path) {
                match self.media_cleanup_apply_one(paths, run_id, group, member, Path::new(&quarantine_root)) {
                    Ok(bytes) => {
                        summary.applied_actions += 1;
                        summary.bytes_quarantined = summary.bytes_quarantined.saturating_add(bytes);
                    }
                    Err(_) => summary.failed_actions += 1,
                }
            }
        }
        let status = if summary.failed_actions == 0 { "applied" } else { "attention" };
        self.media_cleanup_finish(run_id, APPLY_FINISH, json!({"status": status}))?;
        Ok(summary)
    }

    /// `apply_one_action`: planned journal row, verified move, then one publication transaction;
    /// a failed publication restores the source or leaves the action in `attention`.
    fn media_cleanup_apply_one(
        &self, paths: &AppPaths, run_id: &str, group: &MediaCleanupGroup, member: &MediaCleanupGroupMember,
        quarantine_root: &Path,
    ) -> Result<u64, String> {
        self.media_cleanup_check_boundary()?;
        let source = PathBuf::from(&member.path);
        let keeper = PathBuf::from(&group.keeper_path);
        if paths_equivalent_with_aliases(paths, &member.path, &group.keeper_path) {
            return Err(media_cleanup_refused(format!(
                "cleanup source resolves to the selected keeper path: {}",
                member.path
            )));
        }
        let mut snapshots = self
            .media_cleanup_snapshots(run_id, &[&member.path, &group.keeper_path])?
            .into_iter();
        let source_snapshot = snapshots.next().flatten().ok_or_else(media_cleanup_no_rows)?;
        let keeper_snapshot = snapshots.next().flatten().ok_or_else(media_cleanup_no_rows)?;
        media_cleanup_verify_unchanged(&member.path, &source_snapshot)?;
        media_cleanup_verify_unchanged(&group.keeper_path, &keeper_snapshot)?;
        let size_bytes = i64::try_from(group.size_bytes).unwrap_or(i64::MAX);
        verify_path(&source, size_bytes, &group.full_sha256).map_err(media_cleanup_engine_error)?;
        verify_path(&keeper, size_bytes, &group.full_sha256).map_err(media_cleanup_engine_error)?;
        let library = self.media_cleanup_library()?;
        if let Some(source_item) = member.library_item_id.as_deref() {
            let current_path = library.path_of(source_item).ok_or_else(|| {
                media_cleanup_refused(format!("cleanup source library item is missing: {source_item}"))
            })?;
            if !paths_equivalent_with_aliases(paths, current_path, &member.path) {
                return Err(media_cleanup_refused(format!(
                    "cleanup source library path changed after inventory: item={source_item}; expected={}; current={current_path}",
                    member.path
                )));
            }
        }
        let source_library_paths = library.items_for_path(paths, &member.path);
        let source_library_path = member.library_item_id.as_deref().and_then(|source_item| {
            source_library_paths
                .iter()
                .find(|item| item.library_item_id == source_item)
                .map(|item| item.original_media_path.clone())
        });
        if member.library_item_id.is_some() && source_library_path.is_none() {
            return Err(media_cleanup_refused("cleanup source library owner disappeared after inventory"));
        }
        if let Some(keeper_item) = group.keeper_library_item_id.as_deref() {
            let current_path = library.path_of(keeper_item).ok_or_else(|| {
                media_cleanup_refused(format!("cleanup keeper library item is missing: {keeper_item}"))
            })?;
            if !paths_equivalent_with_aliases(paths, current_path, &group.keeper_path) {
                return Err(media_cleanup_refused(format!(
                    "cleanup keeper library path changed after approval: item={keeper_item}; expected={}; current={current_path}",
                    group.keeper_path
                )));
            }
        }
        let keeper_library_paths = library.items_for_path(paths, &group.keeper_path);
        drop(library);
        let keeper_library_path = group.keeper_library_item_id.as_deref().and_then(|keeper_item| {
            keeper_library_paths
                .iter()
                .find(|item| item.library_item_id == keeper_item)
                .map(|item| item.original_media_path.clone())
        });
        if group.keeper_library_item_id.is_some() && keeper_library_path.is_none() {
            return Err(media_cleanup_refused("cleanup keeper library owner disappeared after approval"));
        }
        let action_id = Uuid::new_v4().to_string();
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| format!(".{}", value.to_ascii_lowercase()))
            .unwrap_or_default();
        let digest_prefix = group
            .full_sha256
            .get(..16)
            .ok_or_else(|| media_cleanup_refused("cleanup group has no full digest"))?;
        let quarantine_path = quarantine_root.join(run_id).join(format!("{digest_prefix}_{action_id}{extension}"));
        media_cleanup_profile_allows(paths, &source)?;
        media_cleanup_profile_allows(paths, &quarantine_path)?;
        let relinked_identities = if group.keeper_library_item_id.is_some() {
            self.media_cleanup_item_identities(&source_library_paths)?
        } else {
            Vec::new()
        };
        let relinked_media_ids = relinked_identities
            .iter()
            .filter(|identity| identity.service == "youtube")
            .map(|identity| identity.media_id.clone())
            .collect::<Vec<_>>();
        let quarantine_text = quarantine_path.to_string_lossy().to_string();
        let now = now_ms();
        let journal = serde_json::to_string(&CleanupRelinkJournal {
            version: 2,
            media_ids: relinked_media_ids,
            source_library_media_path: source_library_path,
            source_library_paths: source_library_paths.clone(),
            identities: relinked_identities.clone(),
        })
        .map_err(media_cleanup_engine_error)?;
        let mut action = json!({
            "vv_id": action_id, "run_id": run_id, "group_id": group.group_id, "source_path": member.path,
            "quarantine_path": quarantine_text, "keeper_path": group.keeper_path,
            "source_library_item_id": member.library_item_id, "keeper_library_item_id": group.keeper_library_item_id,
            "relinked_media_ids_json": journal, "size_bytes": size_bytes, "full_sha256": group.full_sha256,
            "status": "planned", "error": null, "applied_at_ms": null, "rolled_back_at_ms": null,
            "created_at_ms": now, "updated_at_ms": now,
        });
        bind_literal_text_fields(&mut action)?;
        let action_key = localization_record_key(&[&action_id])?;
        let source_key = media_cleanup_file_key(run_id, &member.path)?;
        let source_items = source_library_paths
            .iter()
            .enumerate()
            .map(|(index, item)| {
                json!({
                    "index": index, "item": identifier_binding(&item.library_item_id),
                    "path": media_cleanup_literal(&item.original_media_path),
                })
            })
            .collect::<Vec<_>>();
        let changed_source_item = |receipt: &Value| {
            receipt["item"]
                .as_u64()
                .and_then(|index| source_library_paths.get(usize::try_from(index).ok()?))
                .map(|item| item.library_item_id.clone())
                .unwrap_or_default()
        };
        {
            let _writer = self.lock_trial_work()?;
            let receipt = self.media_cleanup_mutate(APPLY_PLAN, run_id, json!({
                "source_key": source_key, "keeper_key": media_cleanup_file_key(run_id, &group.keeper_path)?,
                "source_snapshot": source_snapshot.binding(&member.path),
                "keeper_snapshot": keeper_snapshot.binding(&group.keeper_path),
                "source_items": source_items, "action_key": action_key, "action": action, "now": now,
            }))?;
            match receipt["verdict"].as_str() {
                Some("ok") => {}
                Some("source_snapshot") => {
                    return Err(media_cleanup_refused(format!(
                        "cleanup inventory row changed before publication: {}",
                        member.path
                    )))
                }
                Some("keeper_snapshot") => {
                    return Err(media_cleanup_refused(format!(
                        "cleanup inventory row changed before publication: {}",
                        group.keeper_path
                    )))
                }
                Some("source_item") => {
                    return Err(media_cleanup_refused(format!(
                        "cleanup source library path changed before action planning: {}",
                        changed_source_item(&receipt)
                    )))
                }
                _ => {
                    return Err(media_cleanup_boundary_refusal(&receipt)
                        .unwrap_or_else(|| "Unexpected media cleanup planning receipt".to_string()))
                }
            }
        }

        // The durable planned row is committed before crossing the filesystem boundary. No
        // writer lock or transaction is held while files are read or moved.
        let move_result = media_cleanup_step("apply.planned")
            .and_then(|()| {
                move_verified(&source, &quarantine_path, size_bytes, &group.full_sha256)
                    .map_err(media_cleanup_engine_error)
            })
            .and_then(|()| media_cleanup_step("apply.moved"));
        let mut published_pairs = Vec::new();
        if source_library_paths.is_empty() {
            published_pairs.push((member.path.clone(), group.keeper_path.clone()));
        }
        for item in &source_library_paths {
            published_pairs.push((item.original_media_path.clone(), group.keeper_path.clone()));
        }
        if let Some(keeper_path) = keeper_library_path.as_deref() {
            published_pairs.push((group.keeper_path.clone(), keeper_path.to_owned()));
        }
        published_pairs.push((source.to_string_lossy().to_string(), quarantine_text.clone()));
        let result = move_result.map_err(MediaCleanupUnpublished::RolledBack).and_then(|()| {
            let rolled_back = MediaCleanupUnpublished::RolledBack;
            let identities = relinked_identities
                .iter()
                .enumerate()
                .map(|(index, identity)| {
                    json!({
                        "index": index, "service": media_cleanup_literal(&identity.service),
                        "media_id": media_cleanup_literal(&identity.media_id),
                        "source": identifier_binding(&identity.source_library_item_id),
                    })
                })
                .collect::<Vec<_>>();
            let params = json!({
                "action_key": action_key, "source_items": source_items,
                "literal_keeper_path": media_cleanup_literal(&group.keeper_path), "identities": identities,
                "keeper": group.keeper_library_item_id.as_deref().map(identifier_binding),
                "source_key": source_key, "source_snapshot": source_snapshot.binding(&member.path),
                "observations": media_cleanup_observations(&published_pairs).map_err(rolled_back)?,
            });
            let receipt = self.media_cleanup_publish_settled(
                "apply.publication", APPLY_PUBLISH, run_id, params, "media_cleanup_action", &action_key,
            )?;
            let refusal = match receipt["verdict"].as_str() {
                Some("ok") => None,
                Some("planned" | "fenced") => {
                    Some(format!("cleanup action journal changed before publication: {action_id}"))
                }
                Some("source_item") => Some(format!(
                    "cleanup source library path changed concurrently: {}",
                    changed_source_item(&receipt)
                )),
                Some("identity") => {
                    let identity = receipt["identity"]
                        .as_u64()
                        .and_then(|index| relinked_identities.get(usize::try_from(index).ok()?));
                    Some(format!(
                        "cleanup identity changed concurrently: {}:{}",
                        identity.map_or("", |identity| identity.service.as_str()),
                        identity.map_or("", |identity| identity.media_id.as_str())
                    ))
                }
                Some("file") => Some(format!("cleanup file journal row is missing: {}", member.path)),
                _ => {
                    return Err(rolled_back(
                        media_cleanup_boundary_refusal(&receipt)
                            .unwrap_or_else(|| "Unexpected media cleanup publication receipt".to_string()),
                    ))
                }
            };
            if let Some(refusal) = refusal {
                return Err(rolled_back(media_cleanup_refused(refusal)));
            }
            media_cleanup_forget_observations(&published_pairs);
            let _ = media_cleanup_step("apply.published");
            Ok(())
        });
        let error = match result {
            Ok(()) => return Ok(group.size_bytes),
            // The file stays where it is and the action is marked for rollback (best effort: the
            // mark only lands on a still planned action, and a late publication then refuses).
            Err(MediaCleanupUnpublished::Unknown(error)) => {
                return Err(match self.media_cleanup_journal(ACTION_FAILED, run_id, json!({
                    "action_key": action_key, "status": "attention", "error": media_cleanup_literal(&error),
                })) {
                    Ok(()) => error,
                    Err(mark_error) => format!("{error}; recording the attention state also failed: {mark_error}"),
                })
            }
            Err(MediaCleanupUnpublished::RolledBack(error)) => error,
        };
        let moved_to_quarantine = quarantine_path.exists() && !source.exists();
        let recovery_error = if moved_to_quarantine {
            media_cleanup_step("apply.compensation")
                .and_then(|()| {
                    move_verified(&quarantine_path, &source, size_bytes, &group.full_sha256)
                        .map_err(media_cleanup_engine_error)
                })
                .err()
        } else {
            None
        };
        let still_quarantined = quarantine_path.exists() && !source.exists();
        let invalidation_error = if still_quarantined {
            let mut pairs = Vec::new();
            if source_library_paths.is_empty() {
                pairs.push((member.path.clone(), quarantine_text.clone()));
            }
            for item in &source_library_paths {
                pairs.push((item.original_media_path.clone(), quarantine_text.clone()));
            }
            self.media_cleanup_invalidate(run_id, &pairs, "apply.attention_invalidation").err()
        } else {
            None
        };
        let error_text = recovery_error
            .as_ref()
            .map(|recovery| format!("{error}; restoring the source after the database failure also failed: {recovery}"))
            .unwrap_or_else(|| error.clone());
        let error_text = invalidation_error
            .as_ref()
            .map(|invalidation| {
                format!("{error_text}; persisting attention-path availability invalidation also failed: {invalidation}")
            })
            .unwrap_or(error_text);
        self.media_cleanup_journal(ACTION_FAILED, run_id, json!({
            "action_key": action_key, "status": if still_quarantined { "attention" } else { "failed" },
            "error": media_cleanup_literal(&error_text),
        }))?;
        Err(invalidation_error.unwrap_or(error))
    }

    /// `rollback_run`: restores every planned, applied or attention action, newest first, then the
    /// applied reconciliation relinks.
    pub fn desktop_media_cleanup_rollback(
        &self, paths: &AppPaths, run_id: &str,
    ) -> Result<MediaCleanupApplySummary, String> {
        self.media_cleanup_check_boundary()?;
        let statements = self.media_cleanup_read(OPEN_ACTIONS, run_id)?;
        let mut actions = media_cleanup_rows(&statements, 0)?
            .iter()
            .map(|row| {
                Ok(MediaCleanupOpenAction {
                    id: media_cleanup_required_text(&row["id"], "id")?,
                    source_path: media_cleanup_required_text(&row["source_path"], "source_path")?,
                    quarantine_path: media_cleanup_required_text(&row["quarantine_path"], "quarantine_path")?,
                    keeper_path: media_cleanup_required_text(&row["keeper_path"], "keeper_path")?,
                    keeper_library_item_id: media_cleanup_text(&row["keeper_library_item_id"]),
                    source_library_item_id: media_cleanup_text(&row["source_library_item_id"]),
                    relinked_media_ids_json: media_cleanup_required_text(
                        &row["relinked_media_ids_json"],
                        "relinked_media_ids_json",
                    )?,
                    size_bytes: media_cleanup_integer(&row["size_bytes"], "size_bytes")?,
                    full_sha256: media_cleanup_required_text(&row["full_sha256"], "full_sha256")?,
                    created_at_ms: media_cleanup_integer(&row["created_at_ms"], "created_at_ms")?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        actions.sort_by(|left, right| {
            right.created_at_ms.cmp(&left.created_at_ms).then_with(|| left.id.cmp(&right.id))
        });
        let mut summary = MediaCleanupApplySummary {
            run_id: run_id.to_string(),
            approved_groups: 0,
            applied_actions: 0,
            failed_actions: 0,
            bytes_quarantined: 0,
        };
        for action in &actions {
            match self.media_cleanup_rollback_one(paths, run_id, action) {
                Ok(()) => summary.applied_actions += 1,
                Err(error) => {
                    summary.failed_actions += 1;
                    self.media_cleanup_journal(ACTION_ATTENTION, run_id, json!({
                        "action_key": localization_record_key(&[&action.id])?,
                        "error": media_cleanup_literal(&error),
                    }))?;
                }
            }
        }
        let (reconciliation_rolled_back, reconciliation_failed) = self.media_cleanup_rollback_relinks(paths, run_id)?;
        summary.applied_actions = summary.applied_actions.saturating_add(reconciliation_rolled_back);
        summary.failed_actions = summary.failed_actions.saturating_add(reconciliation_failed);
        let status = if summary.failed_actions == 0 { "rolled_back" } else { "attention" };
        self.media_cleanup_finish(run_id, ROLLBACK_FINISH, json!({"status": status}))?;
        Ok(summary)
    }

    fn media_cleanup_rollback_one(
        &self, paths: &AppPaths, run_id: &str, action: &MediaCleanupOpenAction,
    ) -> Result<(), String> {
        let source = PathBuf::from(&action.source_path);
        let quarantine = PathBuf::from(&action.quarantine_path);
        self.media_cleanup_check_boundary()?;
        let source_exists = source.exists();
        let quarantine_exists = quarantine.exists();
        if source_exists && quarantine_exists {
            return Err(media_cleanup_refused(format!(
                "rollback found both source and quarantine copies: source={}; quarantine={}",
                source.to_string_lossy(),
                quarantine.to_string_lossy()
            )));
        }
        if !source_exists && !quarantine_exists {
            return Err(media_cleanup_refused(format!(
                "rollback found neither source nor quarantine copy: source={}; quarantine={}",
                source.to_string_lossy(),
                quarantine.to_string_lossy()
            )));
        }
        let relink_journal =
            parse_cleanup_relink_journal(&action.relinked_media_ids_json).map_err(media_cleanup_engine_error)?;
        let journaled_source_paths = if relink_journal.source_library_paths.is_empty() {
            action
                .source_library_item_id
                .as_deref()
                .map(|source_item| CleanupLibraryPathJournal {
                    library_item_id: source_item.to_string(),
                    original_media_path: relink_journal
                        .source_library_media_path
                        .clone()
                        .unwrap_or_else(|| action.source_path.clone()),
                })
                .into_iter()
                .collect::<Vec<_>>()
        } else {
            relink_journal.source_library_paths.clone()
        };
        let item_ids = journaled_source_paths.iter().map(|item| item.library_item_id.as_str()).collect::<Vec<_>>();
        let current_paths = if item_ids.is_empty() { HashMap::new() } else { self.media_cleanup_item_paths(&item_ids)? };
        let mut source_library_paths = Vec::new();
        for source_item in &journaled_source_paths {
            let current_path = current_paths.get(&source_item.library_item_id).cloned().ok_or_else(|| {
                media_cleanup_refused(format!(
                    "rollback source library item is missing: {}",
                    source_item.library_item_id
                ))
            })?;
            if current_path != source_item.original_media_path
                && !paths_equivalent_with_aliases(paths, &current_path, &source_item.original_media_path)
                && !paths_equivalent_with_aliases(paths, &current_path, &action.keeper_path)
            {
                return Err(media_cleanup_refused(format!(
                    "rollback refused to overwrite a library path changed after cleanup: item={}; current={current_path}",
                    source_item.library_item_id
                )));
            }
            source_library_paths.push((
                source_item.library_item_id.clone(),
                current_path,
                source_item.original_media_path.clone(),
            ));
        }
        media_cleanup_profile_allows(paths, &source)?;
        media_cleanup_profile_allows(paths, &quarantine)?;
        if quarantine_exists {
            move_verified(&quarantine, &source, action.size_bytes, &action.full_sha256)
        } else {
            verify_path(&source, action.size_bytes, &action.full_sha256)
        }
        .map_err(media_cleanup_engine_error)?;
        let _ = media_cleanup_step("rollback.moved");

        let journaled_identities = match action.keeper_library_item_id.as_deref() {
            None => Vec::new(),
            Some(_) if relink_journal.identities.is_empty() => action
                .source_library_item_id
                .as_deref()
                .into_iter()
                .flat_map(|source_item| {
                    relink_journal.media_ids.iter().map(move |media_id| CleanupIdentityRelinkJournal {
                        service: "youtube".to_string(),
                        media_id: media_id.clone(),
                        source_library_item_id: source_item.to_string(),
                    })
                })
                .collect::<Vec<_>>(),
            Some(_) => relink_journal.identities.clone(),
        };
        let mut pairs = source_library_paths
            .iter()
            .map(|(_, current_path, original_path)| (current_path.clone(), original_path.clone()))
            .collect::<Vec<_>>();
        pairs.push((quarantine.to_string_lossy().to_string(), source.to_string_lossy().to_string()));
        let action_key = localization_record_key(&[&action.id])?;
        let database_result = (|| -> Result<(), MediaCleanupUnpublished> {
            let rolled_back = MediaCleanupUnpublished::RolledBack;
            let items = source_library_paths
                .iter()
                .enumerate()
                .map(|(index, (item, current_path, original_path))| {
                    json!({
                        "index": index, "item": identifier_binding(item),
                        "current": media_cleanup_literal(current_path), "original": media_cleanup_literal(original_path),
                    })
                })
                .collect::<Vec<_>>();
            let identities = journaled_identities
                .iter()
                .enumerate()
                .map(|(index, identity)| {
                    json!({
                        "index": index, "service": media_cleanup_literal(&identity.service),
                        "media_id": media_cleanup_literal(&identity.media_id),
                        "source": identifier_binding(&identity.source_library_item_id),
                    })
                })
                .collect::<Vec<_>>();
            let params = json!({
                "action_key": action_key, "items": items, "identities": identities,
                "keeper": action.keeper_library_item_id.as_deref().map(identifier_binding),
                "file_key": media_cleanup_file_key(run_id, &action.source_path).map_err(rolled_back)?,
                "literal_file_path": media_cleanup_literal(&action.source_path),
                "observations": media_cleanup_observations(&pairs).map_err(rolled_back)?,
            });
            let receipt = self.media_cleanup_publish_settled(
                "rollback.publication", ROLLBACK_PUBLISH, run_id, params, "media_cleanup_action", &action_key,
            )?;
            let refusal = match receipt["verdict"].as_str() {
                Some("ok") => None,
                Some("fenced") => Some(format!("rollback cleanup action journal row is missing: {}", action.id)),
                Some("source_item") => Some(format!(
                    "rollback source library path changed concurrently: {}",
                    receipt["item"]
                        .as_u64()
                        .and_then(|index| source_library_paths.get(usize::try_from(index).ok()?))
                        .map_or("", |item| item.0.as_str())
                )),
                Some("identity") => {
                    let identity = receipt["identity"]
                        .as_u64()
                        .and_then(|index| journaled_identities.get(usize::try_from(index).ok()?));
                    Some(format!(
                        "rollback identity changed after cleanup: {}:{}",
                        identity.map_or("", |identity| identity.service.as_str()),
                        identity.map_or("", |identity| identity.media_id.as_str())
                    ))
                }
                Some("file") => Some(format!("rollback cleanup file journal row is missing: {}", action.source_path)),
                Some("action") => Some(format!("rollback cleanup action journal row is missing: {}", action.id)),
                _ => {
                    return Err(rolled_back(
                        media_cleanup_boundary_refusal(&receipt)
                            .unwrap_or_else(|| "Unexpected media cleanup rollback receipt".to_string()),
                    ))
                }
            };
            match refusal {
                Some(refusal) => Err(rolled_back(media_cleanup_refused(refusal))),
                None => Ok(()),
            }
        })();
        let database_error = match database_result {
            Ok(()) => {
                media_cleanup_forget_observations(&pairs);
                return Ok(());
            }
            // No file is moved on an unknown outcome: the restored file stays at its source, the
            // caller marks the open action for another rollback, which finds the source and
            // finishes the journal (or finds the action already rolled back).
            Err(MediaCleanupUnpublished::Unknown(error)) => return Err(error),
            Err(MediaCleanupUnpublished::RolledBack(error)) => error,
        };
        let mut compensation_error = None;
        if quarantine_exists && source.exists() && !quarantine.exists() {
            if let Err(error) = media_cleanup_step("rollback.compensation").and_then(|()| {
                move_verified(&source, &quarantine, action.size_bytes, &action.full_sha256)
                    .map_err(media_cleanup_engine_error)
            }) {
                compensation_error = Some(error);
            }
        }
        // The metadata transaction did not commit, but the file may have crossed either
        // filesystem boundary: invalidate independently so a restart cannot trust old evidence.
        if let Err(invalidation_error) = self.media_cleanup_invalidate(run_id, &pairs, "rollback.attention_invalidation") {
            return Err(media_cleanup_refused(format!(
                "rollback database update failed ({database_error}); attention-path availability invalidation also failed ({invalidation_error})"
            )));
        }
        if let Some(compensation_error) = compensation_error {
            return Err(media_cleanup_refused(format!(
                "rollback database update failed ({database_error}); restoring the quarantine copy also failed ({compensation_error})"
            )));
        }
        Err(database_error)
    }

    /// `rollback_reconciliation_relinks`: restores each applied relink's original library path.
    /// Items indexed by reconciliation stay in the library, as in the original.
    fn media_cleanup_rollback_relinks(&self, paths: &AppPaths, run_id: &str) -> Result<(usize, usize), String> {
        let statements = self.media_cleanup_read(APPLIED_RELINKS, run_id)?;
        let null_column = media_cleanup_null_column;
        let mut rows = Vec::new();
        for row in media_cleanup_rows(&statements, 0)? {
            rows.push((
                media_cleanup_required_text(&row["candidate_id"], "candidate_id")?,
                media_cleanup_text(&row["physical_path"]).ok_or_else(|| null_column(1, "physical_path"))?,
                media_cleanup_required_text(&row["library_item_id"], "library_item_id")?,
                media_cleanup_text(&row["library_path"]).ok_or_else(|| null_column(3, "library_path"))?,
            ));
        }
        rows.sort_by(|left, right| right.0.cmp(&left.0));
        let mut rolled_back = 0_usize;
        let mut failed = 0_usize;
        for (candidate_id, physical_path, library_item_id, original_path) in rows {
            let candidate_key = localization_record_key(&[run_id, &candidate_id])?;
            let result = (|| -> Result<(), String> {
                let missing = || {
                    media_cleanup_refused(format!(
                        "reconciliation rollback library item is missing: {library_item_id}"
                    ))
                };
                let current = self
                    .media_cleanup_item_paths(&[&library_item_id])?
                    .remove(&library_item_id)
                    .ok_or_else(missing)?;
                if !paths_equivalent_with_aliases(paths, &current, &physical_path)
                    && !paths_equivalent_with_aliases(paths, &current, &original_path)
                {
                    return Err(media_cleanup_refused(format!(
                        "reconciliation rollback refused to overwrite a path changed after apply: item={library_item_id}; current={current}"
                    )));
                }
                let pairs = [(current.clone(), original_path.clone())];
                let receipt = self
                    .media_cleanup_publish_settled(
                        "reconciliation.rollback.publication",
                        RELINK_ROLLBACK_PUBLISH,
                        run_id,
                        json!({
                            "item": identifier_binding(&library_item_id),
                            "literal_current": media_cleanup_literal(&current),
                            "literal_original": media_cleanup_literal(&original_path), "candidate_key": candidate_key,
                            "observations": media_cleanup_observations(&pairs)?,
                        }),
                        "media_cleanup_reconciliation_candidate",
                        &candidate_key,
                    )
                    .map_err(MediaCleanupUnpublished::text)?;
                match receipt["verdict"].as_str() {
                    Some("ok") => {}
                    Some("missing") => return Err(missing()),
                    Some("changed") => {
                        return Err(media_cleanup_refused(format!(
                            "reconciliation rollback path changed concurrently: {library_item_id}"
                        )))
                    }
                    Some("fenced" | "candidate") => {
                        return Err(media_cleanup_refused(format!(
                            "cleanup reconciliation candidate changed before publication: {candidate_id}"
                        )))
                    }
                    _ => {
                        return Err(media_cleanup_boundary_refusal(&receipt)
                            .unwrap_or_else(|| "Unexpected media cleanup rollback receipt".to_string()))
                    }
                }
                media_cleanup_forget_observations(&pairs);
                Ok(())
            })();
            match result {
                Ok(()) => rolled_back += 1,
                Err(error) => {
                    failed += 1;
                    self.media_cleanup_journal(CANDIDATE_ROLLBACK_ATTENTION, run_id, json!({
                        "candidate_key": candidate_key, "error": media_cleanup_literal(&error),
                    }))?;
                }
            }
        }
        Ok((rolled_back, failed))
    }

    /// `apply_reconciliation`: applies the preview's deterministic relinks, then indexes its
    /// physical-only files; ambiguous rows stay untouched.
    pub fn desktop_media_cleanup_reconciliation_apply(
        &self, paths: &AppPaths, run_id: &str,
    ) -> Result<MediaCleanupReconciliationSummary, String> {
        let preview = self.desktop_media_cleanup_reconciliation_preview(paths, run_id)?;
        self.media_cleanup_check_boundary()?;
        let mut failed = 0_usize;
        let relinks = preview.candidates.iter().filter(|row| row.disposition == "deterministic_relink");
        let indexes = preview.candidates.iter().filter(|row| row.disposition == "index_new");
        for candidate in relinks.chain(indexes) {
            let candidate_key = localization_record_key(&[run_id, &candidate.candidate_id])?;
            let result = if candidate.disposition == "deterministic_relink" {
                self.media_cleanup_relink(run_id, candidate, &candidate_key)
            } else {
                self.media_cleanup_index(paths, run_id, candidate, &candidate_key)
            };
            if let Err(error) = result {
                failed += 1;
                self.media_cleanup_journal(CANDIDATE_ERROR, run_id, json!({
                    "candidate_key": candidate_key, "disposition": candidate.disposition,
                    "error": media_cleanup_literal(&error),
                }))?;
            }
        }
        self.media_cleanup_finish(
            run_id,
            RECONCILIATION_FINISH,
            json!({"failed": i64::try_from(failed).unwrap_or(i64::MAX)}),
        )?;
        self.media_cleanup_reconciliation_summary(run_id)
    }

    fn media_cleanup_relink(
        &self, run_id: &str, candidate: &MediaCleanupReconciliationCandidate, candidate_key: &str,
    ) -> Result<(), String> {
        self.media_cleanup_check_boundary()?;
        let physical_path = candidate
            .physical_path
            .as_deref()
            .ok_or_else(|| media_cleanup_refused("relink candidate has no physical path"))?;
        let library_item_id = candidate
            .library_item_id
            .as_deref()
            .ok_or_else(|| media_cleanup_refused("relink candidate has no library item"))?;
        let old_path = candidate
            .library_path
            .as_deref()
            .ok_or_else(|| media_cleanup_refused("relink candidate has no prior library path"))?;
        let snapshot = self
            .media_cleanup_snapshots(run_id, &[physical_path])?
            .pop()
            .flatten()
            .ok_or_else(media_cleanup_no_rows)?;
        media_cleanup_verify_unchanged(physical_path, &snapshot)?;
        match std::fs::metadata(old_path) {
            Ok(old_metadata) if old_metadata.is_file() && old_metadata.len() == 0 => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => {
                return Err(media_cleanup_refused(format!(
                    "reconciliation refused because the old library path is no longer missing or zero-byte: {old_path}"
                )));
            }
            Err(error) => {
                return Err(media_cleanup_refused(format!(
                    "reconciliation could not prove the old library path missing: {old_path}: {error}"
                )));
            }
        }
        let pairs = [(old_path.to_owned(), physical_path.to_owned())];
        let receipt = self
            .media_cleanup_publish_settled(
                "reconciliation.relink.publication",
                RELINK_PUBLISH,
                run_id,
                json!({
                    "item": identifier_binding(library_item_id), "literal_old_path": media_cleanup_literal(old_path),
                    "literal_physical_path": media_cleanup_literal(physical_path), "candidate_key": candidate_key,
                    "file_key": media_cleanup_file_key(run_id, physical_path)?, "snapshot": snapshot.binding(physical_path),
                    "observations": media_cleanup_observations(&pairs)?,
                }),
                "media_cleanup_reconciliation_candidate",
                candidate_key,
            )
            .map_err(MediaCleanupUnpublished::text)?;
        match receipt["verdict"].as_str() {
            Some("ok") => {}
            Some("snapshot") => {
                return Err(media_cleanup_refused(format!(
                    "cleanup inventory row changed before publication: {physical_path}"
                )))
            }
            Some("missing") => {
                return Err(media_cleanup_refused(format!(
                    "reconciliation library item is missing: {library_item_id}"
                )))
            }
            Some("changed") => {
                return Err(media_cleanup_refused(format!(
                    "reconciliation library path changed after preview: item={library_item_id}; expected={old_path}; current={}",
                    receipt["current"].as_str().unwrap_or_default()
                )))
            }
            Some("fenced" | "candidate") => {
                return Err(media_cleanup_refused(format!(
                    "cleanup reconciliation candidate changed before publication: {}",
                    candidate.candidate_id
                )))
            }
            _ => {
                return Err(media_cleanup_boundary_refusal(&receipt)
                    .unwrap_or_else(|| "Unexpected media cleanup reconciliation receipt".to_string()))
            }
        }
        media_cleanup_forget_observations(&pairs);
        Ok(())
    }

    fn media_cleanup_index(
        &self, paths: &AppPaths, run_id: &str, candidate: &MediaCleanupReconciliationCandidate, candidate_key: &str,
    ) -> Result<(), String> {
        self.media_cleanup_check_boundary()?;
        let physical_path = candidate
            .physical_path
            .as_deref()
            .ok_or_else(|| media_cleanup_refused("index candidate has no physical path"))?;
        let canonical_path = Path::new(physical_path).canonicalize().map_err(media_cleanup_engine_error)?;
        let canonical_text = canonical_path.to_string_lossy().to_string();
        let snapshot = self
            .media_cleanup_snapshots(run_id, &[physical_path])?
            .pop()
            .flatten()
            .ok_or_else(media_cleanup_no_rows)?;
        media_cleanup_verify_unchanged(physical_path, &snapshot)?;
        let existing = self.media_cleanup_library()?.items_for_path(paths, &canonical_text).into_iter().next();
        // `library::prepare_media_item`, as the original; copies probe with the hardened options.
        let prepared = match existing {
            Some(_) => None,
            None if self_contained_profile(paths) => Some(
                library::prepare_isolated_local_media_item(paths, &canonical_path, &canonical_text)
                    .map_err(media_cleanup_engine_error)?,
            ),
            None => Some(
                library::prepare_media_item(paths, &canonical_path, "local_file", &canonical_text, None)
                    .map_err(media_cleanup_engine_error)?,
            ),
        };
        let new_item = prepared.as_ref().map(media_cleanup_new_library_row).transpose()?;
        let receipt = self
            .media_cleanup_publish_settled(
                "reconciliation.index.publication",
                INDEX_PUBLISH,
                run_id,
                json!({
                    "literal_canonical_path": media_cleanup_literal(&canonical_text), "candidate_key": candidate_key,
                    "file_key": media_cleanup_file_key(run_id, physical_path)?, "snapshot": snapshot.binding(physical_path),
                    "new_item": new_item, "new_binding": prepared.as_ref().map(|item| identifier_binding(&item.id)),
                }),
                "media_cleanup_reconciliation_candidate",
                candidate_key,
            )
            .map_err(MediaCleanupUnpublished::text)?;
        match receipt["verdict"].as_str() {
            Some("ok") => Ok(()),
            Some("snapshot") => Err(media_cleanup_refused(format!(
                "cleanup inventory row changed before publication: {physical_path}"
            ))),
            Some("prepared") => Err(media_cleanup_refused("reconciliation import lost its prepared media item")),
            Some("fenced" | "candidate") => Err(media_cleanup_refused(format!(
                "cleanup reconciliation candidate changed before publication: {}",
                candidate.candidate_id
            ))),
            _ => Err(media_cleanup_boundary_refusal(&receipt)
                .unwrap_or_else(|| "Unexpected media cleanup reconciliation receipt".to_string())),
        }
    }
}

/// WP-0354 MT-03 group C, temporary: DELETE IN MT-05 together with `rusqlite`. Pins the two
/// literals above to the text `EngineError::Database(rusqlite::Error)` renders today.
#[cfg(test)]
mod wp0354_sqlite_error_text_pin_delete_in_mt05 {
    use super::*;

    #[test]
    fn media_cleanup_no_rows_literal_equals_the_rusqlite_error_text() {
        assert_eq!(
            media_cleanup_no_rows(),
            EngineError::Database(rusqlite::Error::QueryReturnedNoRows).to_string()
        );
    }

    #[test]
    fn media_cleanup_no_rows_null_column_literal_equals_the_rusqlite_error_text() {
        for (index, name) in [(1usize, "physical_path"), (2, "library_item_id"), (0, ""), (17, "a b")] {
            assert_eq!(
                media_cleanup_null_column(index, name),
                EngineError::Database(rusqlite::Error::InvalidColumnType(
                    index,
                    name.to_string(),
                    rusqlite::types::Type::Null,
                ))
                .to_string()
            );
        }
    }
}
