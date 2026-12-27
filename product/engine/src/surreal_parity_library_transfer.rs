//! WP-0353 command parity (library_transfer): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_library_transfer.rs`.
//!
//! The SQLite originals (`video_libraries::import_video_library_bundle`,
//! `video_libraries::transfer_video_library_metadata`) rewrote library metadata one row per SQLite
//! transaction with no overall transaction. These ports keep each row's final values but write
//! them in bounded, recoverable chunks:
//! - The run is split into "units" in the SQLite loop order (one library, the active library,
//!   one subscription, one library item, or the subscription move). Before the first write of a
//!   run, and again before the first write of a re-planned remainder ("segment"), every record the
//!   segment will change is exported with its exact stored values and types to
//!   `config/library_transfer_runs/<run id>/segment_NNN.json` (JSON lines: a header, one chunk per
//!   line with each record's `b`efore and `a`fter values and the observation rows it invalidates,
//!   then `{"end":n}`); the file's SHA-256 is written next to it and recorded on the run. A
//!   transfer also records its one-time listing in `inputs.json` (hashed the same way).
//! - Each chunk is one SurrealDB transaction that first checks that every record still holds the
//!   exported values (otherwise it writes nothing and the remainder is re-planned from the current
//!   state) and commits the run checkpoint `library_transfer_run.applied_units` together with its
//!   writes. Repeating the same action resumes an interrupted run at its first unapplied chunk; the
//!   applied prefix is always exact. While a run is unfinished, other runs are refused.
//! - `desktop_library_transfer_undo` restores the exported values of every applied chunk whose
//!   records still hold what the run wrote, and reports the records that changed since. It is
//!   idempotent and also releases an unfinished run. Without it, a manual restore applies each
//!   applied chunk's `b` values (chunks before the run's `applied_units`, newest first).
//!
//! `desktop_resync_local_fallback_downloads` ports `library::resync_local_fallback_downloads`
//! (copy -> verify -> relink -> delete-after-verify) and deletes only what the original deletes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::library::{self, FallbackResyncReport, LibraryItem};
use crate::paths::AppPaths;
use crate::surreal_store_text::{guard_leaves, with_text, TRANSFER_SUMMARY_TEXT};
use crate::subscriptions::{self, YoutubeSubscriptionUpsert};
use crate::surreal_desktop_library::MEDIA_COLUMNS;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::video_libraries::{
    self, VideoLibraryBundleFile, VideoLibraryBundleSummary, VideoLibraryMetadataTransferRequest,
    VideoLibraryMetadataTransferSummary, VIDEO_LIBRARY_BUNDLE_SCHEMA_VERSION,
};
use crate::EngineError;

/// Library-item units per chunk transaction: about 1-3 s per chunk of 1,000 at 163k-item scale,
/// so 500 keeps every request far below the store client's 20 s request timeout.
const ITEM_CHUNK_UNITS: usize = 500;
/// Library, active-library and subscription units per chunk transaction.
const SMALL_CHUNK_UNITS: usize = 100;
const READ_BATCH: usize = 2_000;
const SCAN_PAGE: usize = 4_000;
const OBSERVATION_PAGE: usize = 20_000;
/// Re-plans of a stale remainder within one invocation before the run stops (resumable).
const MAX_REPLANS: usize = 3;
const MAX_CONFLICT_RETRIES: usize = 3;
const RUNS_DIR: &str = "library_transfer_runs";
const SEGMENT_FORMAT: &str = "voxvulgi.library_transfer.segment.v1";
const KIND_IMPORT: &str = "video_library_bundle_import";
const KIND_TRANSFER: &str = "video_library_metadata_transfer";
const SUPPORTED_KINDS: [&str; 7] = ["none", "null", "string", "uuid", "int", "float", "bool"];

const T_ITEM: &str = "library_item";
const T_LIBRARY: &str = "video_library";
const T_META: &str = "meta";
const T_SUBSCRIPTION: &str = "youtube_subscription";
const T_GROUP: &str = "youtube_subscription_group";
const T_MEMBER: &str = "youtube_subscription_group_member";
const ACTIVE_LIBRARY_KEY: &str = "active_video_library_id";

/// The columns `library::upsert_item_metadata` writes plus `youtube_video_candidate`, which the
/// SQLite insert/update triggers recompute from them.
const ITEM_FIELDS: [&str; 13] = [
    "created_at_ms", "source_type", "source_uri", "title", "media_path", "duration_ms", "width", "height",
    "container", "video_codec", "audio_codec", "thumbnail_path", "youtube_video_candidate",
];

const DEFINE_RUN_TABLE: &str = "DEFINE TABLE IF NOT EXISTS library_transfer_run SCHEMALESS;";

const RUNNING_RUNS: &str = "SELECT *, <string> record::id(id) AS run_id FROM library_transfer_run WHERE status = 'running';";

const RUN_BY_ID: &str =
    "SELECT *, <string> record::id(id) AS run_id FROM ONLY type::record('library_transfer_run', <uuid> string::slice($id, 1));";

const CREATE_RUN: &str = r#"
BEGIN TRANSACTION;
LET $running = SELECT VALUE id FROM library_transfer_run WHERE status = 'running';
IF array::len($running) = 0 {
    CREATE type::record('library_transfer_run', <uuid> string::slice($id, 1)) CONTENT {
        kind: $kind, fingerprint: string::slice($fingerprint, 1), status: 'running',
        total_units: $total_units, applied_units: 0, segment: -1, segments: [],
        run_dir: string::slice($run_dir, 1), summary: $vv_strip($summary, $vv_transfer_summary_text),
        created_at_ms: $now, updated_at_ms: $now,
        inputs_sha256: IF $inputs_sha256 = NULL { NULL } ELSE { string::slice($inputs_sha256, 1) }
    } RETURN NONE;
};
RETURN { library_transfer_run_created: array::len($running) = 0 };
COMMIT TRANSACTION;
"#;

const ADD_SEGMENT: &str = r#"
BEGIN TRANSACTION;
LET $run = type::record('library_transfer_run', <uuid> string::slice($id, 1));
LET $ok = $run.status = 'running' AND $run.applied_units = $first_unit;
IF $ok {
    UPDATE $run SET segment = $segment, updated_at_ms = $now, segments += {
        segment: $segment, file: string::slice($file, 1), sha256: string::slice($sha256, 1), first_unit: $first_unit
    } RETURN NONE;
};
RETURN { library_transfer_segment: $ok };
COMMIT TRANSACTION;
"#;

const FINISH_RUN: &str = r#"
BEGIN TRANSACTION;
LET $run = type::record('library_transfer_run', <uuid> string::slice($id, 1));
LET $ok = $run.status = 'running' AND $run.applied_units = $run.total_units;
IF $ok { UPDATE $run SET status = 'complete', completed_at_ms = $now, updated_at_ms = $now RETURN NONE; };
RETURN { library_transfer_finished: $ok };
COMMIT TRANSACTION;
"#;

const MARK_UNDONE: &str = r#"
UPDATE type::record('library_transfer_run', <uuid> string::slice($id, 1))
    SET status = 'undone', undone_at_ms = $now, updated_at_ms = $now,
        undo = object::extend($undo, { receipt: string::slice($undo.receipt, 1) }) RETURN NONE;
RETURN { library_transfer_undone: true };
"#;

/// Every stored field (with its SurrealDB type) of the requested records; `NONE` for a missing one.
const READ_RECORDS: &str = r#"
LET $rec = |$q| type::record($q.t, IF $q.k[0] = 'uuid' { <uuid> string::slice($q.k[1], 1) } ELSE { string::slice($q.k[1], 1) });
RETURN { library_transfer_rows: $reqs.map(|$q| {
    LET $row = SELECT * FROM ONLY $rec($q);
    RETURN IF $row = NONE { NONE }
        ELSE IF $fields = NULL { object::entries($row).filter(|$e| $e[0] != 'id').map(|$e| [$e[0], type::of($e[1]), $e[1]]) }
        ELSE { $fields.map(|$f| [$f, type::of($row[$f]), $row[$f]]) };
}) };
"#;

/// Primary-key range page of every stored field (typed) of a small table.
const TABLE_PAGE: &str = r#"
SELECT id AS cursor, <string> record::id(id) AS key, type::of(record::id(id)) AS kind,
    object::entries($this).filter(|$e| $e[0] != 'id').map(|$e| [$e[0], type::of($e[1]), $e[1]]) AS fields
FROM type::table($table) WHERE $cursor = NULL OR id > $cursor LIMIT $limit;
"#;

/// Primary-key range pages without per-row functions (about 3 s for 163k library items).
const ITEM_PATH_PAGE: &str =
    "SELECT id AS cursor, vv_id, media_path FROM library_item WHERE $cursor = NULL OR id > $cursor LIMIT $limit;";
const OBSERVATION_ROWS_PAGE: &str =
    "SELECT id AS cursor, * FROM media_availability_observation WHERE $cursor = NULL OR id > $cursor LIMIT $limit;";

/// One chunk: every record guard and set guard is checked against the current state first; only
/// when all hold (and the run checkpoint is where this chunk starts) are the writes, the
/// `media_availability_observation` invalidations (SQLite `persist_media_path_observation_*`) and
/// the checkpoint committed together.
const APPLY_CHUNK: &str = r#"
BEGIN TRANSACTION;
LET $val = |$p| IF $p[0] = 'none' { NONE } ELSE IF $p[0] = 'null' { NULL }
    ELSE IF $p[0] = 'string' { string::slice($p[1], 1) }
    ELSE IF $p[0] = 'uuid' { <uuid> string::slice($p[1], 1) } ELSE { $p[1] };
LET $rec = |$op| type::record($op.t, IF $op.k[0] = 'uuid' { <uuid> string::slice($op.k[1], 1) } ELSE { string::slice($op.k[1], 1) });
LET $same = |$row, $fields| $fields.all(|$f| type::of($row[$f[0]]) = $f[1] AND $row[$f[0]] = $val([$f[1], $f[2]]));
LET $holds = |$op| {
    LET $row = SELECT * FROM ONLY $rec($op);
    RETURN IF $op.m IN ['c', 'a'] { ($row = NONE) } ELSE { ($row != NONE AND $same($row, $op.b)) };
};
LET $stale_ops = $ops.map(|$op, $i| IF $holds($op) { NONE } ELSE { $i }).filter(|$x| $x != NONE);
LET $stale_sets = $sets.map(|$g, $i| {
    LET $v = string::slice($g.v, 1);
    LET $found = SELECT VALUE <string> record::id(id) FROM type::table($g.t)
        WHERE type::field($g.f) != NONE AND type::field($g.f) != NULL AND <string> type::field($g.f) = $v;
    LET $expected = $g.e.map(|$k| string::slice($k, 1));
    RETURN IF array::len($found) = array::len($expected) AND $found.all(|$k| $k IN $expected) { NONE } ELSE { $i };
}).filter(|$x| $x != NONE);
LET $run_record = IF $run = NULL { NONE } ELSE { type::record('library_transfer_run', <uuid> string::slice($run.id, 1)) };
LET $run_ok = $run = NULL OR ($run_record.status = 'running' AND $run_record.applied_units = $run.start
    AND $run_record.segment = $run.segment);
LET $obs_paths = $obs.map(|$p| string::slice($p, 1));
LET $extra_ids = $obs_extra.map(|$row| type::record('media_availability_observation', string::slice($row[0], 1)));
LET $extra_paths = $obs_extra.map(|$row| string::slice($row[1], 1));
LET $ready = $run_ok AND array::len($stale_ops) = 0 AND array::len($stale_sets) = 0;
IF $ready {
    FOR $op IN $ops {
        LET $r = $rec($op);
        LET $content = object::from_entries($op.a.map(|$f| [$f[0], $val([$f[1], $f[2]])]));
        IF $op.m = 'c' { CREATE $r CONTENT $content RETURN NONE; }
        ELSE IF $op.m = 'u' { UPDATE $r MERGE $content RETURN NONE; }
        ELSE IF $op.m = 'd' { DELETE $r RETURN NONE; }
        ELSE IF $op.m = 'r' { DELETE $r RETURN NONE; CREATE $r CONTENT $content RETURN NONE; };
    };
    -- SQLite: INSERT ... ON CONFLICT(path) DO UPDATE. Rows live under the migration key of their
    -- path; rows another writer created under other ids were found by the planner's scan.
    FOR $p IN $obs_paths {
        LET $k = type::record('media_availability_observation', crypto::sha256(encoding::json::encode([['str', $p]])));
        IF record::exists($k) {
            UPDATE $k SET invalidated_at_ms = $now, next_refresh_at_ms = 0 RETURN NONE;
        } ELSE IF $p NOT IN $extra_paths {
            CREATE $k CONTENT { path: $p, state: 'unreachable', observed_at_ms: 0, source: 'invalidated', duration_ms: 0,
                next_refresh_at_ms: 0, invalidated_at_ms: $now } RETURN NONE;
        };
    };
    IF array::len($extra_ids) > 0 {
        UPDATE $extra_ids SET invalidated_at_ms = $now, next_refresh_at_ms = 0 RETURN NONE;
    };
    IF $run != NULL {
        UPDATE $run_record SET applied_units = $run.end,
            summary = $vv_strip($run.summary, $vv_transfer_summary_text), updated_at_ms = $now RETURN NONE;
    };
};
RETURN { library_transfer_chunk: true, applied: $ready, run_ok: $run_ok, stale_ops: $stale_ops, stale_sets: $stale_sets };
COMMIT TRANSACTION;
"#;

/// Read-only: which of `$ops` currently hold their guard (used by undo to classify records).
const CLASSIFY: &str = r#"
BEGIN READ ONLY;
LET $val = |$p| IF $p[0] = 'none' { NONE } ELSE IF $p[0] = 'null' { NULL }
    ELSE IF $p[0] = 'string' { string::slice($p[1], 1) }
    ELSE IF $p[0] = 'uuid' { <uuid> string::slice($p[1], 1) } ELSE { $p[1] };
LET $rec = |$op| type::record($op.t, IF $op.k[0] = 'uuid' { <uuid> string::slice($op.k[1], 1) } ELSE { string::slice($op.k[1], 1) });
LET $same = |$row, $fields| $fields.all(|$f| type::of($row[$f[0]]) = $f[1] AND $row[$f[0]] = $val([$f[1], $f[2]]));
LET $holds = |$op| {
    LET $row = SELECT * FROM ONLY $rec($op);
    RETURN IF $op.m IN ['c', 'a'] { ($row = NONE) } ELSE { ($row != NONE AND $same($row, $op.b)) };
};
RETURN { library_transfer_holds: $ops.map(|$op| $holds($op)) };
COMMIT;
"#;

// ------------------------------------------------------------------------------------------------
// Typed values and records

/// A stored value with its SurrealDB type (`type::of`), so guards and restores are exact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Typed(String, Value);

impl Typed {
    fn none() -> Self { Self("none".into(), Value::Null) }
    fn null() -> Self { Self("null".into(), Value::Null) }
    fn text(value: &str) -> Self { Self("string".into(), Value::String(value.to_owned())) }
    fn int(value: i64) -> Self { Self("int".into(), json!(value)) }
    fn opt_text(value: Option<&str>) -> Self { value.map_or_else(Self::null, Self::text) }
    fn opt_int(value: Option<i64>) -> Self { value.map_or_else(Self::null, Self::int) }
    /// `*_id` values: the migration stored canonical UUID text as native UUIDs.
    fn id(value: &str) -> Self {
        if canonical_uuid(value) { Self("uuid".into(), Value::String(value.to_owned())) } else { Self::text(value) }
    }
    fn opt_id(value: Option<&str>) -> Self { value.map_or_else(Self::null, Self::id) }
    fn missing(&self) -> bool { self.0 == "none" || self.0 == "null" }
    fn text_value(&self) -> Option<&str> {
        matches!(self.0.as_str(), "string" | "uuid").then(|| self.1.as_str()).flatten()
    }
    fn int_value(&self) -> Option<i64> { (self.0 == "int").then(|| self.1.as_i64()).flatten() }
    /// SQLite stored these flags as INTEGER 1; tolerate a boolean written by a SurrealDB writer.
    fn is_one(&self) -> bool { self.int_value() == Some(1) || self.1 == Value::Bool(true) }
    fn wire(&self) -> Value {
        match self.0.as_str() {
            "string" | "uuid" => json!(format!("~{}", self.1.as_str().unwrap_or_default())),
            _ => self.1.clone(),
        }
    }
}

type Row = BTreeMap<String, Typed>;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Key {
    table: String,
    uuid: bool,
    key: String,
}

impl Key {
    /// Tables the migration keyed by their SQLite primary key (`library_item`, `youtube_subscription`, `meta`).
    fn id(table: &str, id: &str) -> Self {
        Self { table: table.to_owned(), uuid: canonical_uuid(id), key: id.to_owned() }
    }
    /// Tables the migration keyed by the SHA-256 of their typed primary key.
    fn hashed(table: &str, parts: &[&str]) -> Self {
        let typed: Vec<[&str; 2]> = parts.iter().map(|part| ["str", *part]).collect();
        let bytes = serde_json::to_vec(&typed).unwrap_or_default();
        Self { table: table.to_owned(), uuid: false, key: hex::encode(Sha256::digest(bytes)) }
    }
    fn wire(&self) -> Value {
        json!([if self.uuid { "uuid" } else { "string" }, format!("~{}", self.key)])
    }
    fn label(&self) -> String { format!("{}:{}", self.table, self.key) }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Op {
    key: Key,
    /// c create, u update, d delete, r delete-and-recreate, g guard only, a guard absent.
    m: String,
    b: Vec<(String, Typed)>,
    a: Vec<(String, Typed)>,
}

impl Op {
    fn wire(&self) -> Value {
        let fields = |list: &[(String, Typed)]| -> Vec<Value> {
            list.iter().map(|(field, value)| json!([field, value.0, value.wire()])).collect()
        };
        json!({"t": self.key.table, "k": self.key.wire(), "m": self.m, "b": fields(&self.b), "a": fields(&self.a)})
    }

    /// The operation that restores `b` over what this one wrote (`None` for guards).
    fn inverse(&self) -> Option<Op> {
        let restored_fields = |fields: &[(String, Typed)]| -> Vec<(String, Typed)> {
            fields.iter().filter(|(field, _)| self.a.iter().any(|(written, _)| written == field)).cloned().collect()
        };
        let (m, b, a) = match self.m.as_str() {
            "c" => ("d", self.a.clone(), Vec::new()),
            "d" => ("c", Vec::new(), self.b.clone()),
            "u" => ("u", self.a.clone(), restored_fields(&self.b)),
            "r" => ("r", self.a.clone(), self.b.clone()),
            _ => return None,
        };
        Some(Op { key: self.key.clone(), m: m.into(), b, a })
    }

    /// Guard that holds once this operation's writes are in place.
    fn effect_guard(&self) -> Op {
        let (m, b) = match self.m.as_str() {
            "d" => ("a", Vec::new()),
            _ => ("g", self.a.clone()),
        };
        Op { key: self.key.clone(), m: m.into(), b, a: Vec::new() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SetGuard {
    t: String,
    f: String,
    v: String,
    e: Vec<String>,
}

impl SetGuard {
    fn wire(&self) -> Value {
        json!({"t": self.t, "f": self.f, "v": format!("~{}", self.v),
            "e": self.e.iter().map(|key| format!("~{key}")).collect::<Vec<_>>()})
    }
}

/// One transaction's worth of planned work; also one line of a segment file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Chunk {
    first_unit: usize,
    end_unit: usize,
    ops: Vec<Op>,
    sets: Vec<SetGuard>,
    /// Paths whose availability observation the SQLite writes invalidated (old path always, new
    /// path when it differs beyond ASCII case), which is also the in-process memory to clear.
    obs: Vec<String>,
    /// `(record key, path)` of stored observation rows for `obs` paths under non-migration keys.
    #[serde(default)]
    obs_extra: Vec<(String, String)>,
    /// Every stored `media_availability_observation` row for `obs`, before the chunk.
    #[serde(default)]
    observations_before: Vec<Value>,
    /// Summary after this chunk, when the chunk changes it.
    summary: Option<Value>,
}

impl Chunk {
    fn writes_nothing(&self) -> bool {
        self.obs.is_empty() && self.summary.is_none() && self.ops.iter().all(|op| matches!(op.m.as_str(), "g" | "a"))
    }
}

/// First line of a segment file; one `Chunk` per following line, then `{"end": <chunks>}`.
#[derive(Serialize, Deserialize)]
struct SegmentHeader {
    format: String,
    run_id: String,
    kind: String,
    fingerprint: String,
    segment: usize,
    first_unit: usize,
    total_units: usize,
    created_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SegmentRef {
    segment: usize,
    file: String,
    sha256: String,
    first_unit: usize,
}

#[derive(Clone, Debug, Deserialize)]
struct RunRecord {
    run_id: String,
    kind: String,
    fingerprint: String,
    total_units: usize,
    applied_units: usize,
    #[serde(default)]
    segments: Vec<SegmentRef>,
    run_dir: String,
    #[serde(default)]
    inputs_sha256: Option<String>,
    #[serde(default)]
    summary: Value,
}

/// Streams a segment file (JSON lines) to a temporary sibling, hashing every byte, and renames
/// it into place only when complete and synced.
struct SegmentWriter {
    file: std::io::BufWriter<std::fs::File>,
    hasher: Sha256,
    temporary: PathBuf,
    path: PathBuf,
}

impl SegmentWriter {
    fn create(path: PathBuf) -> Result<Self, String> {
        let temporary = path.with_extension("json.partial");
        let file = std::fs::File::create(&temporary).map_err(|error| EngineError::from(error).to_string())?;
        Ok(Self { file: std::io::BufWriter::new(file), hasher: Sha256::new(), temporary, path })
    }

    fn line(&mut self, value: &impl Serialize) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        self.hasher.update(&bytes);
        self.file.write_all(&bytes).map_err(|error| EngineError::from(error).to_string())
    }

    fn finish(self) -> Result<String, String> {
        let file = self.file.into_inner().map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| EngineError::from(error).to_string())?;
        drop(file);
        std::fs::rename(&self.temporary, &self.path).map_err(|error| EngineError::from(error).to_string())?;
        let sha256 = hex::encode(self.hasher.finalize());
        let name = self.path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
        crate::persistence::atomic_write_text(&self.path.with_file_name(format!("{name}.sha256")), &format!("{sha256}  {name}\n"))
            .map_err(|error| EngineError::from(error).to_string())?;
        Ok(sha256)
    }

    fn discard(self) {
        drop(self.file);
        let _ = std::fs::remove_file(&self.temporary);
    }
}

/// Verifies a recorded segment file and returns its header and the byte offset of every chunk line.
fn segment_index(path: &Path, sha256: &str) -> Result<(SegmentHeader, Vec<u64>), String> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).map_err(|error| format!("Could not read {}: {error}", path.to_string_lossy()))?;
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut offsets = Vec::new();
    let (mut header, mut ended, mut offset, mut line) = (None, false, 0_u64, Vec::new());
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&line);
        if header.is_none() {
            header = Some(serde_json::from_slice::<SegmentHeader>(&line).map_err(|error| format!("Invalid segment header: {error}"))?);
        } else if line.starts_with(b"{\"end\"") {
            ended = true;
        } else {
            offsets.push(offset);
        }
        offset += read as u64;
    }
    if hex::encode(hasher.finalize()) != sha256 || !ended {
        return Err(refused(format!("{} does not match its recorded SHA-256; nothing was changed", path.to_string_lossy())));
    }
    let header = header.ok_or_else(|| refused(format!("{} is empty", path.to_string_lossy())))?;
    Ok((header, offsets))
}

fn segment_chunk(path: &Path, offset: u64) -> Result<Chunk, String> {
    use std::io::{BufRead, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(offset)).map_err(|error| error.to_string())?;
    let mut line = Vec::new();
    std::io::BufReader::new(file).read_until(b'\n', &mut line).map_err(|error| error.to_string())?;
    serde_json::from_slice(&line).map_err(|error| format!("Invalid segment chunk: {error}"))
}

#[derive(Deserialize)]
struct ChunkOutcome {
    applied: bool,
    run_ok: bool,
    #[serde(default)]
    stale_ops: Vec<usize>,
    #[serde(default)]
    stale_sets: Vec<usize>,
}

/// Result of `desktop_library_transfer_undo`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTransferUndoReport {
    pub run_id: String,
    pub kind: String,
    pub chunks: usize,
    pub records_restored: usize,
    pub records_already_restored: usize,
    /// Records that changed after the run wrote them; they are left as they are.
    pub records_changed_since: usize,
    pub changed_records: Vec<String>,
    pub receipt_path: String,
}

#[derive(Deserialize)]
struct PagedItem {
    cursor: String,
    #[serde(flatten)]
    item: LibraryItem,
}

#[derive(Deserialize)]
struct TypedPageRow {
    cursor: String,
    key: String,
    kind: String,
    fields: Vec<(String, String, Value)>,
}

// ------------------------------------------------------------------------------------------------
// Planning model: replays the SQLite statements over the loaded rows and records, per chunk, the
// exact before/after values of every record touched and every set lookup it depended on.

#[derive(Default)]
struct Touch {
    initial: Option<Row>,
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    existence: bool,
    replaced: bool,
}

#[derive(Default)]
struct Model {
    rows: HashMap<String, HashMap<Key, Option<Row>>>,
    full: HashSet<Key>,
    complete_tables: HashSet<String>,
    touched: Vec<Key>,
    touches: HashMap<Key, Touch>,
    sets: Vec<SetGuard>,
    set_seen: HashSet<(String, String, String)>,
}

impl Model {
    fn load(&mut self, key: Key, row: Option<Row>, full: bool) {
        if full && row.is_some() {
            self.full.insert(key.clone());
        }
        self.rows.entry(key.table.clone()).or_default().insert(key, row);
    }

    fn slot(&self, key: &Key) -> Option<&Option<Row>> {
        self.rows.get(&key.table).and_then(|table| table.get(key))
    }

    fn slot_mut(&mut self, key: &Key) -> Result<&mut Option<Row>, String> {
        self.rows.get_mut(&key.table).and_then(|table| table.get_mut(key))
            .ok_or_else(|| format!("internal error: {} was not loaded", key.label()))
    }

    fn touch(&mut self, key: &Key) -> Result<&mut Touch, String> {
        if !self.touches.contains_key(key) {
            let initial = self.slot(key).ok_or_else(|| format!("internal error: {} was not loaded", key.label()))?.clone();
            self.touched.push(key.clone());
            self.touches.insert(key.clone(), Touch { initial, ..Touch::default() });
        }
        Ok(self.touches.get_mut(key).expect("touched record"))
    }

    fn exists(&mut self, key: &Key) -> Result<bool, String> {
        self.touch(key)?.existence = true;
        Ok(self.slot(key).is_some_and(Option::is_some))
    }

    fn get(&mut self, key: &Key, field: &str) -> Result<Typed, String> {
        self.touch(key)?.reads.insert(field.to_owned());
        let row = self.slot(key).and_then(Option::as_ref).ok_or("internal error: read of a missing record")?;
        Ok(row.get(field).cloned().unwrap_or_else(Typed::none))
    }

    fn set(&mut self, key: &Key, field: &str, value: Typed) -> Result<(), String> {
        self.touch(key)?.writes.insert(field.to_owned());
        self.slot_mut(key)?.as_mut().ok_or("internal error: write to a missing record")?.insert(field.to_owned(), value);
        Ok(())
    }

    fn create(&mut self, key: &Key, row: Row) -> Result<(), String> {
        let touch = self.touch(key)?;
        if touch.initial.is_some() {
            touch.replaced = true;
        }
        touch.writes.extend(row.keys().cloned());
        let slot = self.slot_mut(key)?;
        if slot.is_some() {
            return Err(format!("internal error: {} already exists", key.label()));
        }
        *slot = Some(row);
        Ok(())
    }

    fn delete(&mut self, key: &Key) -> Result<(), String> {
        self.touch(key)?;
        *self.slot_mut(key)? = None;
        Ok(())
    }

    /// Current rows of a completely loaded table whose `field` text equals `value`, recording a
    /// set guard on the chunk-initial result.
    fn find(&mut self, table: &str, field: &str, value: &str) -> Result<Vec<Key>, String> {
        if !self.complete_tables.contains(table) {
            return Err(format!("internal error: {table} was not loaded completely"));
        }
        let matches = |row: &Option<Row>| {
            row.as_ref().and_then(|row| row.get(field)).and_then(Typed::text_value) == Some(value)
        };
        let empty = HashMap::new();
        let rows = self.rows.get(table).unwrap_or(&empty);
        let mut current: Vec<Key> = rows.iter().filter(|(_, row)| matches(row)).map(|(key, _)| key.clone()).collect();
        current.sort_by(|left, right| left.key.cmp(&right.key));
        let guard = (table.to_owned(), field.to_owned(), value.to_owned());
        let expected: Option<Vec<String>> = (!self.set_seen.contains(&guard)).then(|| {
            rows.iter().filter(|(key, row)| matches(self.touches.get(*key).map_or(*row, |touch| &touch.initial)))
                .map(|(key, _)| key.key.clone()).collect()
        });
        if let Some(expected) = expected {
            self.set_seen.insert(guard);
            self.sets.push(SetGuard { t: table.into(), f: field.into(), v: value.into(), e: expected });
        }
        Ok(current)
    }

    fn finish_chunk(&mut self) -> Result<(Vec<Op>, Vec<SetGuard>), String> {
        let mut ops = Vec::new();
        for key in std::mem::take(&mut self.touched) {
            let touch = self.touches.remove(&key).expect("touched record");
            let current = self.slot(&key).cloned().flatten();
            let all = |row: &Row| row.iter().map(|(field, value)| (field.clone(), value.clone())).collect::<Vec<_>>();
            let pick = |row: &Row, fields: &BTreeSet<String>| fields.iter()
                .map(|field| (field.clone(), row.get(field).cloned().unwrap_or_else(Typed::none))).collect::<Vec<_>>();
            let needs_full = |key: &Key| if self.full.contains(key) { Ok(()) } else {
                Err(format!("internal error: {} was not loaded completely", key.label()))
            };
            let (m, b, a) = match (&touch.initial, &current) {
                (None, None) if touch.existence => ("a", Vec::new(), Vec::new()),
                (None, None) => continue,
                (None, Some(row)) => ("c", Vec::new(), all(row)),
                (Some(initial), None) => { needs_full(&key)?; ("d", all(initial), Vec::new()) }
                (Some(initial), Some(row)) if touch.replaced => { needs_full(&key)?; ("r", all(initial), all(row)) }
                (Some(initial), Some(row)) if !touch.writes.is_empty() => {
                    let guarded: BTreeSet<String> = touch.reads.union(&touch.writes).cloned().collect();
                    ("u", pick(initial, &guarded), pick(row, &touch.writes))
                }
                (Some(initial), Some(_)) => ("g", pick(initial, &touch.reads), Vec::new()),
            };
            if let Some((field, value)) = b.iter().chain(a.iter()).find(|(_, value)| !SUPPORTED_KINDS.contains(&value.0.as_str())) {
                return Err(refused(format!(
                    "{}.{field} holds a {} value this transfer cannot restore exactly; nothing was changed",
                    key.table, value.0
                )));
            }
            ops.push(Op { key, m: m.into(), b, a });
        }
        self.set_seen.clear();
        Ok((ops, std::mem::take(&mut self.sets)))
    }

    /// Drops the rows of `table` a later chunk cannot touch again (bounded planning memory).
    fn evict(&mut self, table: &str, keep: &HashSet<Key>) {
        if let Some(rows) = self.rows.get_mut(table) {
            rows.retain(|key, _| keep.contains(key));
        }
        self.full.retain(|key| key.table != table || keep.contains(key));
    }
}

/// Availability-observation invalidations of one chunk, with the SQLite rewrite rule: the old
/// path is always invalidated, the new one only when it differs beyond ASCII case.
#[derive(Default)]
struct Observations {
    paths: Vec<String>,
    seen: HashSet<String>,
}

impl Observations {
    fn add(&mut self, path: &str) {
        if self.seen.insert(path.to_owned()) {
            self.paths.push(path.to_owned());
        }
    }
    fn rewrite(&mut self, old: &str, new: &str) {
        self.add(old);
        if !old.eq_ignore_ascii_case(new) {
            self.add(new);
        }
    }
    fn single(&mut self, path: &str) {
        self.add(path);
    }
}

type Emit<'a> = dyn FnMut(Chunk) -> Result<(), String> + 'a;

/// Groups consecutive units of one class into chunks of at most `cap` units and hands every
/// finished chunk to `emit` (which writes it to the segment file).
struct ChunkBuilder<'a, 'b> {
    emit: &'a mut Emit<'b>,
    open: Option<(u8, usize, usize)>,
    obs: Observations,
    summary: Option<Value>,
}

impl<'a, 'b> ChunkBuilder<'a, 'b> {
    fn new(emit: &'a mut Emit<'b>) -> Self { Self { emit, open: None, obs: Observations::default(), summary: None } }

    fn begin(&mut self, model: &mut Model, unit: usize, class: u8, cap: usize) -> Result<(), String> {
        match self.open {
            Some((open_class, first, count)) if open_class == class && count < cap => {
                self.open = Some((class, first, count + 1));
            }
            Some(_) => {
                self.close(model, unit)?;
                self.open = Some((class, unit, 1));
            }
            None => self.open = Some((class, unit, 1)),
        }
        Ok(())
    }

    fn close(&mut self, model: &mut Model, end_unit: usize) -> Result<(), String> {
        if let Some((_, first_unit, _)) = self.open.take() {
            let (ops, sets) = model.finish_chunk()?;
            let obs = std::mem::take(&mut self.obs);
            (self.emit)(Chunk {
                first_unit, end_unit, ops, sets, obs: obs.paths, summary: self.summary.take(), ..Chunk::default()
            })?;
        }
        Ok(())
    }
}

/// Stored observation rows by path: `(record key, stored under the migration key, compact row JSON)`.
type ObservationIndex = HashMap<String, Vec<(String, bool, Box<str>)>>;

fn attach_observations(index: &ObservationIndex, chunk: &mut Chunk) {
    for path in &chunk.obs {
        for (key, keyed, row) in index.get(path).map(Vec::as_slice).unwrap_or_default() {
            chunk.observations_before.push(serde_json::from_str(row).unwrap_or(Value::Null));
            if !keyed {
                chunk.obs_extra.push((key.clone(), path.clone()));
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Pure helpers

fn canonical_uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|uuid| uuid.to_string() == value)
}

fn refused(message: impl Into<String>) -> String {
    EngineError::InstallFailed(message.into()).to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn projection<T: serde::de::DeserializeOwned>(results: Vec<Value>, field: &str) -> Result<T, String> {
    let value = results.into_iter().find(|row| row.get(field).is_some())
        .ok_or("SurrealDB did not return the requested library transfer result")?;
    serde_json::from_value(value).map_err(|error| format!("Invalid SurrealDB library transfer result: {error}"))
}

fn first_rows<T: serde::de::DeserializeOwned>(results: Vec<Value>) -> Result<Vec<T>, String> {
    let value = results.into_iter().next().ok_or("SurrealDB did not return library transfer rows")?;
    serde_json::from_value(value).map_err(|error| format!("Invalid SurrealDB library transfer rows: {error}"))
}

fn typed_row(fields: Vec<(String, String, Value)>) -> Row {
    fields.into_iter().map(|(field, kind, value)| (field, Typed(kind, value))).collect()
}

fn text_of(value: &Typed) -> &str {
    value.text_value().unwrap_or_default()
}

/// The SQLite `youtube_video_candidate` trigger predicate (ASCII `lower()` and `LIKE`).
fn youtube_video_candidate(source_uri: &str, source_type: &str, media_path: &str, width: &Typed, height: &Typed, codec: &Typed) -> i64 {
    let uri = source_uri.to_ascii_lowercase();
    let youtube = uri.contains("youtube.com") || uri.contains("youtu.be")
        || source_type.to_ascii_lowercase().contains("youtube");
    let path = media_path.to_ascii_lowercase();
    let video = !width.missing() || !height.missing() || !codec.missing()
        || [".mp4", ".mkv", ".webm", ".mov"].iter().any(|extension| path.ends_with(extension));
    i64::from(youtube && video)
}

/// The row `library::upsert_item_metadata` inserts: its 13 columns, the column defaults, and the
/// trigger-computed candidate flag.
fn inserted_item_row(item: &LibraryItem, id: &str, media_path: &str, thumbnail_path: Option<&str>) -> Row {
    let width = Typed::opt_int(item.width);
    let height = Typed::opt_int(item.height);
    let codec = Typed::opt_text(item.video_codec.as_deref());
    let flag = youtube_video_candidate(&item.source_uri, &item.source_type, media_path, &width, &height, &codec);
    let mut row = Row::new();
    row.insert("vv_id".into(), Typed::id(id));
    row.insert("created_at_ms".into(), Typed::int(item.created_at_ms));
    row.insert("source_type".into(), Typed::text(&item.source_type));
    row.insert("source_uri".into(), Typed::text(&item.source_uri));
    row.insert("title".into(), Typed::text(&item.title));
    row.insert("media_path".into(), Typed::text(media_path));
    row.insert("duration_ms".into(), Typed::opt_int(item.duration_ms));
    row.insert("width".into(), width);
    row.insert("height".into(), height);
    row.insert("container".into(), Typed::opt_text(item.container.as_deref()));
    row.insert("video_codec".into(), codec);
    row.insert("audio_codec".into(), Typed::opt_text(item.audio_codec.as_deref()));
    row.insert("thumbnail_path".into(), Typed::opt_text(thumbnail_path));
    row.insert("library_id".into(), Typed::null());
    row.insert("origin".into(), Typed::null());
    row.insert("file_status".into(), Typed::text("available"));
    for field in ["file_status_changed_at_ms", "file_status_change_source", "file_delete_method", "file_redownload_authorized_job_id"] {
        row.insert(field.into(), Typed::null());
    }
    row.insert("youtube_video_candidate".into(), Typed::int(flag));
    row
}

fn runs_root(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join(RUNS_DIR)
}

fn write_hashed(path: &Path, bytes: &[u8]) -> Result<String, String> {
    let sha256 = sha256_hex(bytes);
    crate::persistence::atomic_write_bytes(path, bytes).map_err(|error| EngineError::from(error).to_string())?;
    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
    let sidecar = path.with_file_name(format!("{name}.sha256"));
    crate::persistence::atomic_write_text(&sidecar, &format!("{sha256}  {name}\n"))
        .map_err(|error| EngineError::from(error).to_string())?;
    Ok(sha256)
}

fn append_line(path: &Path, value: &Value) {
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{value}");
        let _ = file.sync_all();
    }
}

fn invalidate_memory(chunk: &Chunk) {
    for path in &chunk.obs {
        library::invalidate_media_path_observation_rewrite_memory(path, path);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TransferInputs {
    source_library_id: String,
    source_root: String,
    target_library_id: String,
    target_root: String,
    copy: bool,
    include_subscriptions: bool,
    /// The SQLite listing taken once at the start: every item under the source root, newest first.
    items: Vec<TransferItem>,
}

/// One listed item; a move only needs its id and listed media path, a copy the whole record.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct TransferItem {
    id: String,
    media_path: String,
    #[serde(default)]
    item: Option<LibraryItem>,
}

#[derive(Deserialize)]
struct ChunkBounds {
    first_unit: usize,
    end_unit: usize,
}

// ------------------------------------------------------------------------------------------------
// Store operations

impl SurrealTrial {
    /// SQLite: `video_libraries::import_video_library_bundle`. Libraries, the active library,
    /// YouTube subscriptions and library item metadata are upserted with the original semantics;
    /// media files are never touched. Repeating the import of the same file resumes an interrupted run.
    pub fn desktop_import_video_library_bundle(
        &self, paths: &AppPaths, in_path: &Path,
    ) -> Result<VideoLibraryBundleSummary, String> {
        let bytes = std::fs::read(in_path).map_err(|error| EngineError::from(error).to_string())?;
        let bundle: VideoLibraryBundleFile =
            serde_json::from_slice(&bytes).map_err(|error| EngineError::from(error).to_string())?;
        if bundle.schema_version != VIDEO_LIBRARY_BUNDLE_SCHEMA_VERSION {
            return Err(refused(format!("unsupported video library bundle schema_version: {}", bundle.schema_version)));
        }
        let fingerprint = sha256_hex(&bytes);
        drop(bytes);
        let summary = VideoLibraryBundleSummary {
            path: in_path.to_string_lossy().to_string(),
            libraries: bundle.libraries.len(),
            youtube_subscriptions: bundle.youtube_subscriptions.len(),
            library_items: bundle.library_items.len(),
        };
        let total_units = bundle.libraries.len() + 1 + bundle.youtube_subscriptions.len() + bundle.library_items.len();
        let resumed = self.lt_running_run(KIND_IMPORT, &fingerprint)?;
        let base = serde_json::to_value(&summary).map_err(|error| error.to_string())?;
        let mut planner = |store: &SurrealTrial, first_unit: usize, now: i64, emit: &mut Emit<'_>| {
            store.lt_plan_import(&bundle, first_unit, now, emit)
        };
        self.lt_drive(paths, KIND_IMPORT, &fingerprint, resumed, total_units, base, None, &mut planner)?;
        Ok(summary)
    }

    /// SQLite: `video_libraries::transfer_video_library_metadata`. Media files are never touched.
    /// Repeating the same transfer resumes an interrupted run.
    pub fn desktop_transfer_video_library_metadata(
        &self, paths: &AppPaths, request: VideoLibraryMetadataTransferRequest,
    ) -> Result<VideoLibraryMetadataTransferSummary, String> {
        let mode = request.mode.trim().to_ascii_lowercase();
        let copy = match mode.as_str() {
            "copy" => true,
            "move" => false,
            _ => return Err(refused(format!("unsupported transfer mode: {}", request.mode))),
        };
        let fingerprint = sha256_hex(json!({
            "source_library_id": request.source_library_id, "target_library_id": request.target_library_id,
            "mode": mode, "include_items": request.include_items, "include_subscriptions": request.include_subscriptions,
        }).to_string().as_bytes());
        let resumed = self.lt_running_run(KIND_TRANSFER, &fingerprint)?;
        let inputs: TransferInputs = match &resumed {
            Some(run) => {
                let path = PathBuf::from(&run.run_dir).join("inputs.json");
                let bytes = std::fs::read(&path).map_err(|error| format!("Could not read {}: {error}", path.to_string_lossy()))?;
                if run.inputs_sha256.as_deref() != Some(sha256_hex(&bytes).as_str()) {
                    return Err(refused(format!("{} does not match its recorded SHA-256; nothing was changed", path.to_string_lossy())));
                }
                serde_json::from_slice(&bytes).map_err(|error| format!("Invalid recorded transfer listing: {error}"))?
            }
            None => {
                let libraries = self.desktop_video_libraries()?;
                let source = libraries.iter().find(|row| row.id == request.source_library_id).ok_or_else(|| {
                    refused(format!("source video library not found: {}", request.source_library_id))
                })?;
                let target = libraries.iter().find(|row| row.id == request.target_library_id).ok_or_else(|| {
                    refused(format!("target video library not found: {}", request.target_library_id))
                })?;
                if source.id == target.id {
                    return Err(refused("source and target libraries must be different"));
                }
                if request.include_subscriptions && copy {
                    // SQLite copied the items first and then failed with this message; refusing
                    // before any write leaves nothing half-done.
                    return Err(refused(
                        "copying saved subscriptions is not supported because subscription source URLs are unique; use move for subscriptions",
                    ));
                }
                let items = if request.include_items { self.lt_items_under_root(&source.root_path)? } else { Vec::new() };
                TransferInputs {
                    source_library_id: source.id.clone(), source_root: source.root_path.clone(),
                    target_library_id: target.id.clone(), target_root: target.root_path.clone(),
                    copy, include_subscriptions: request.include_subscriptions,
                    items: items.into_iter().map(|item| TransferItem {
                        id: item.id.clone(), media_path: item.media_path.clone(), item: copy.then_some(item),
                    }).collect(),
                }
            }
        };
        let item_count = inputs.items.len();
        let base = serde_json::to_value(VideoLibraryMetadataTransferSummary {
            source_library_id: inputs.source_library_id.clone(),
            target_library_id: inputs.target_library_id.clone(),
            mode: mode.clone(),
            items_matched: item_count,
            items_copied: if inputs.copy { item_count } else { 0 },
            items_moved: if inputs.copy { 0 } else { item_count },
            subscriptions_moved: 0,
        }).map_err(|error| error.to_string())?;
        let total_units = item_count + usize::from(inputs.include_subscriptions);
        let recorded = serde_json::to_vec(&inputs).map_err(|error| error.to_string())?;
        let base_for_plan = base.clone();
        let mut planner = |store: &SurrealTrial, first_unit: usize, now: i64, emit: &mut Emit<'_>| {
            store.lt_plan_transfer(&inputs, &base_for_plan, first_unit, now, emit)
        };
        let finished = self.lt_drive(paths, KIND_TRANSFER, &fingerprint, resumed, total_units, base, Some(recorded), &mut planner)?;
        serde_json::from_value(finished).map_err(|error| format!("Invalid library transfer summary: {error}"))
    }

    /// Restores what an import or metadata transfer run wrote (every applied chunk, newest
    /// first). A record that changed after the run wrote it is left as it is and reported.
    /// Availability observations of the affected paths are invalidated again rather than
    /// restored, as for any media path rewrite. Media files are never touched. An unfinished run
    /// can be undone; afterwards other runs are no longer blocked by it.
    pub fn desktop_library_transfer_undo(&self, run_id: &str) -> Result<LibraryTransferUndoReport, String> {
        let run_id = run_id.trim();
        if !canonical_uuid(run_id) {
            return Err(refused("library transfer run not found"));
        }
        self.lt_define_run_table()?;
        let run = self.lt_run_by_id(run_id)?.ok_or_else(|| refused("library transfer run not found"))?;
        let mut applied: Vec<(PathBuf, u64)> = Vec::new();
        for (index, segment) in run.segments.iter().enumerate() {
            let limit = run.segments.get(index + 1).map_or(run.applied_units, |next| next.first_unit);
            let path = PathBuf::from(&run.run_dir).join(&segment.file);
            let (header, offsets) = segment_index(&path, &segment.sha256)?;
            if header.format != SEGMENT_FORMAT || header.run_id != run.run_id || header.segment != segment.segment {
                return Err(refused(format!("{} belongs to another run; nothing was changed", path.to_string_lossy())));
            }
            for offset in offsets {
                let bounds: ChunkBounds = {
                    use std::io::{BufRead, Seek, SeekFrom};
                    let mut file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
                    file.seek(SeekFrom::Start(offset)).map_err(|error| error.to_string())?;
                    let mut line = Vec::new();
                    std::io::BufReader::new(file).read_until(b'\n', &mut line).map_err(|error| error.to_string())?;
                    serde_json::from_slice(&line).map_err(|error| format!("Invalid segment chunk: {error}"))?
                };
                if bounds.end_unit <= limit && bounds.first_unit < limit {
                    applied.push((path.clone(), offset));
                }
            }
        }
        let (mut restored, mut already) = (0_usize, 0_usize);
        let mut changed: Vec<String> = Vec::new();
        for (path, offset) in applied.iter().rev() {
            let chunk = segment_chunk(path, *offset)?;
            let inverse: Vec<Op> = chunk.ops.iter().filter_map(Op::inverse).collect();
            let mut attempt = 0;
            loop {
                let holds = self.lt_classify(&inverse)?;
                let done = self.lt_classify(&inverse.iter().map(Op::effect_guard).collect::<Vec<_>>())?;
                let mut revert = Vec::new();
                let (mut done_count, mut conflicts) = (0_usize, Vec::new());
                for ((op, holds), done) in inverse.iter().zip(holds).zip(done) {
                    if holds { revert.push(op.clone()) } else if done { done_count += 1 } else { conflicts.push(op.key.label()) }
                }
                let undo_chunk = Chunk {
                    ops: revert.clone(), obs: chunk.obs.clone(), obs_extra: chunk.obs_extra.clone(), ..Chunk::default()
                };
                // A failed request may still have committed; the next pass classifies those
                // records as already restored, so retrying (or repeating the undo) is safe.
                let error = match self.lt_apply(None, &undo_chunk, now_ms()) {
                    Ok(outcome) if outcome.applied => {
                        restored += revert.len();
                        already += done_count;
                        changed.extend(conflicts);
                        break;
                    }
                    Ok(_) => "library records kept changing during the undo".to_owned(),
                    Err(error) => error,
                };
                attempt += 1;
                if attempt >= MAX_REPLANS {
                    return Err(refused(format!(
                        "{error}; {restored} records were restored so far. Run the undo again to continue."
                    )));
                }
            }
        }
        let receipt = PathBuf::from(&run.run_dir).join(format!("undo_{}.json", now_ms()));
        let report = LibraryTransferUndoReport {
            run_id: run.run_id.clone(), kind: run.kind.clone(), chunks: applied.len(),
            records_restored: restored, records_already_restored: already, records_changed_since: changed.len(),
            changed_records: changed, receipt_path: receipt.to_string_lossy().to_string(),
        };
        let text = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
        crate::persistence::atomic_write_text(&receipt, &format!("{text}\n")).map_err(|error| EngineError::from(error).to_string())?;
        let _writer = self.lock_trial_work()?;
        let undo = json!({"records_restored": report.records_restored, "records_already_restored": report.records_already_restored,
            "records_changed_since": report.records_changed_since,
            "receipt": format!("~{}", receipt.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default())});
        self.query(MARK_UNDONE, json!({"id": format!("~{}", run.run_id), "undo": undo, "now": now_ms()}))?;
        Ok(report)
    }

    /// SQLite: `library::resync_local_fallback_downloads`. Copies each library file saved under the
    /// local fallback folder to the same relative path on the reachable configured download root,
    /// verifies size and SHA-256, relinks the library record, and only then deletes the fallback
    /// copy. An existing file on the root is never overwritten and its fallback copy is kept.
    pub fn desktop_resync_local_fallback_downloads(&self, paths: &AppPaths) -> Result<FallbackResyncReport, String> {
        let mut report = FallbackResyncReport::default();
        let fallback_root = match paths.local_fallback_download_dir().canonicalize() {
            Ok(path) => path,
            Err(_) => return Ok(report),
        };
        let configured = paths.effective_download_dir().map_err(|error| refused(error.to_string()))?;
        report.configured_root = configured.to_string_lossy().to_string();
        if !crate::paths::download_root_reachable(&configured, Duration::from_secs(5)) {
            return Ok(report);
        }
        report.configured_reachable = true;

        let prefix = fallback_root.to_string_lossy().to_string();
        let rows = self.lt_fallback_rows(&prefix)?;
        report.considered = rows.len();
        if rows.is_empty() {
            return Ok(report);
        }

        let started = now_ms();
        let manifest_dir = paths.cache_dir().join("fallback_resync");
        let manifest_path = manifest_dir.join(format!("resync_{started}.log"));
        // Before the first copy or write: the exact stored values of every record this run may
        // relink, and the availability observations of their old and new paths.
        let keys: Vec<Key> = rows.iter().map(|(key, _)| key.clone()).collect();
        let before = self.lt_read_records(&keys, Some(&ITEM_FIELDS[..]))?;
        let index = self.lt_observation_index()?;
        let mut observed: Vec<Value> = Vec::new();
        for (_, media_path) in &rows {
            let target = Path::new(media_path).strip_prefix(&fallback_root).ok()
                .map(|rel| configured.join(rel).to_string_lossy().to_string());
            for path in std::iter::once(media_path.clone()).chain(target) {
                observed.extend(index.get(&path).into_iter().flatten()
                    .map(|(_, _, row)| serde_json::from_str(row).unwrap_or(Value::Null)));
            }
        }
        let pre_image = json!({
            "format": "voxvulgi.fallback_resync.pre_image.v1", "created_at_ms": started,
            "fallback_root": prefix, "configured_root": report.configured_root,
            "records": keys.iter().zip(&before).map(|(key, row)| json!({"key": key, "fields": row})).collect::<Vec<_>>(),
            "observations_before": observed,
        });
        let pre_image_bytes = serde_json::to_vec(&pre_image).map_err(|error| error.to_string())?;
        write_hashed(&manifest_dir.join(format!("resync_{started}.pre_image.json")), &pre_image_bytes)?;

        let mut manifest = Vec::<String>::new();
        let journal = |manifest: &mut Vec<String>, line: String| {
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&manifest_path) {
                let _ = writeln!(file, "{line}");
                let _ = file.sync_all();
            }
            manifest.push(line);
        };
        for ((key, media_path), stored) in rows.iter().zip(before) {
            let id = &key.key;
            let src = PathBuf::from(media_path);
            if !src.is_file() {
                report.skipped_missing_source += 1;
                journal(&mut manifest, format!("MISSING_SOURCE\t{id}\t{media_path}"));
                continue;
            }
            let rel = match src.strip_prefix(&fallback_root) {
                Ok(rel) => rel.to_path_buf(),
                Err(_) => {
                    report.errors += 1;
                    journal(&mut manifest, format!("REL_FAIL\t{id}\t{media_path}"));
                    continue;
                }
            };
            let target = configured.join(&rel);
            if target.exists() {
                report.skipped_existing_target += 1;
                journal(&mut manifest, format!("TARGET_EXISTS\t{id}\t{}", target.to_string_lossy()));
                continue;
            }
            let copy_result: std::io::Result<()> = (|| {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let tmp = target.with_extension("vvresynctmp");
                let _ = std::fs::remove_file(&tmp);
                std::fs::copy(&src, &tmp)?;
                let src_len = std::fs::metadata(&src)?.len();
                let tmp_len = std::fs::metadata(&tmp)?.len();
                if src_len != tmp_len {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(std::io::Error::other("size mismatch after copy"));
                }
                if library::sha256_of_file(&src)? != library::sha256_of_file(&tmp)? {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(std::io::Error::other("sha256 mismatch after copy"));
                }
                std::fs::rename(&tmp, &target)?;
                Ok(())
            })();
            if let Err(error) = copy_result {
                report.errors += 1;
                journal(&mut manifest, format!("ERROR\t{id}\t{media_path}\t{error}"));
                continue;
            }
            let target_str = target.to_string_lossy().to_string();
            // Relink BEFORE deleting the fallback copy, so the record always points at the
            // verified copy on the configured root even if the delete fails. The relink is
            // refused (and the fallback copy kept) if the record changed since it was exported.
            let relink = match stored.map(typed_row) {
                Some(row) => {
                    let mut obs = Observations::default();
                    obs.rewrite(media_path, &target_str);
                    let field = |name: &str| row.get(name).cloned().unwrap_or_else(Typed::none);
                    let flag = youtube_video_candidate(
                        text_of(&field("source_uri")), text_of(&field("source_type")), &target_str,
                        &field("width"), &field("height"), &field("video_codec"),
                    );
                    let guard = ["media_path", "source_uri", "source_type", "width", "height", "video_codec", "youtube_video_candidate"];
                    let op = Op {
                        key: key.clone(), m: "u".into(),
                        b: guard.iter().map(|name| (name.to_string(), field(name))).collect(),
                        a: vec![("media_path".into(), Typed::text(&target_str)), ("youtube_video_candidate".into(), Typed::int(flag))],
                    };
                    let mut chunk = Chunk { ops: vec![op], obs: obs.paths, ..Chunk::default() };
                    attach_observations(&index, &mut chunk);
                    match self.lt_apply(None, &chunk, now_ms()) {
                        Ok(outcome) => outcome.applied,
                        Err(error) => {
                            journal(&mut manifest, format!("ERROR\t{id}\t{media_path}\t{error}"));
                            return Err(error);
                        }
                    }
                }
                None => false,
            };
            if !relink {
                report.errors += 1;
                journal(&mut manifest, format!(
                    "ERROR\t{id}\t{media_path}\tlibrary record changed before relink; verified copy kept at {target_str}"
                ));
                continue;
            }
            let _ = std::fs::remove_file(&src);
            report.moved += 1;
            journal(&mut manifest, format!("MOVED\t{id}\t{media_path}\t->\t{target_str}"));
        }
        if std::fs::create_dir_all(&manifest_dir).is_ok()
            && crate::persistence::atomic_write_text(&manifest_path, &manifest.join("\n")).is_ok()
        {
            report.manifest_path = Some(manifest_path.to_string_lossy().to_string());
        }
        Ok(report)
    }

    // --------------------------------------------------------------------------------------------
    // Run driver

    fn lt_define_run_table(&self) -> Result<(), String> {
        let _writer = self.lock_trial_work()?;
        self.query(DEFINE_RUN_TABLE, json!({})).map(|_| ())
    }

    /// The unfinished run of the same action and input, if any. Another unfinished run is a refusal:
    /// it has to be finished (repeat it) or undone first.
    fn lt_running_run(&self, kind: &str, fingerprint: &str) -> Result<Option<RunRecord>, String> {
        self.lt_define_run_table()?;
        let running: Vec<RunRecord> = first_rows(self.query(RUNNING_RUNS, json!({}))?)?;
        match running.as_slice() {
            [] => Ok(None),
            [run] if run.kind == kind && run.fingerprint == fingerprint => Ok(Some(run.clone())),
            [run, ..] => Err(refused(format!(
                "an earlier library metadata run ({}) did not finish; repeat that same action to resume it, \
                 or undo run {} first. Nothing was changed. Its records are in {}",
                run.kind, run.run_id, run.run_dir
            ))),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lt_drive(
        &self, paths: &AppPaths, kind: &str, fingerprint: &str, mut run: Option<RunRecord>, total_units: usize,
        base_summary: Value, mut inputs: Option<Vec<u8>>,
        planner: &mut dyn FnMut(&SurrealTrial, usize, i64, &mut Emit<'_>) -> Result<(), String>,
    ) -> Result<Value, String> {
        let mut replans = 0_usize;
        let mut last_error: Option<String> = None;
        loop {
            let first_unit = run.as_ref().map_or(0, |run| run.applied_units);
            if first_unit >= total_units {
                return match run {
                    Some(run) => self.lt_finish(&run),
                    None => Ok(base_summary),
                };
            }
            let (run_id, run_dir, segment) = match &run {
                Some(run) => (run.run_id.clone(), PathBuf::from(&run.run_dir), run.segments.len()),
                None => {
                    let run_id = Uuid::new_v4().to_string();
                    (run_id.clone(), runs_root(paths).join(run_id), 0)
                }
            };
            std::fs::create_dir_all(&run_dir).map_err(|error| EngineError::from(error).to_string())?;
            let fresh = run.is_none();
            let discard_fresh = |run_dir: &Path| {
                for name in ["inputs.json", "inputs.json.sha256"] {
                    let _ = std::fs::remove_file(run_dir.join(name));
                }
                let _ = std::fs::remove_dir(run_dir);
            };
            // The recorded listing is written once, for a new run, and not kept in memory.
            let inputs_sha256 = match (inputs.take(), fresh) {
                (Some(bytes), true) => Some(write_hashed(&run_dir.join("inputs.json"), &bytes)?),
                _ => None,
            };
            // Export the pre-image of the whole segment before its first write.
            let now = now_ms();
            let name = format!("segment_{segment:03}.json");
            let path = run_dir.join(&name);
            let mut writer = SegmentWriter::create(path.clone())?;
            let header = SegmentHeader {
                format: SEGMENT_FORMAT.into(), run_id: run_id.clone(), kind: kind.into(), fingerprint: fingerprint.into(),
                segment, first_unit, total_units, created_at_ms: now,
            };
            let mut index: Option<ObservationIndex> = None;
            let (mut chunks, mut writes) = (0_usize, false);
            let planned = writer.line(&header).and_then(|()| {
                let mut emit = |mut chunk: Chunk| -> Result<(), String> {
                    if !chunk.obs.is_empty() {
                        if index.is_none() {
                            index = Some(self.lt_observation_index()?);
                        }
                        attach_observations(index.as_ref().expect("observation index"), &mut chunk);
                    }
                    writes |= !chunk.writes_nothing();
                    chunks += 1;
                    writer.line(&chunk)
                };
                planner(self, first_unit, now, &mut emit)
            }).and_then(|()| writer.line(&json!({"end": chunks})));
            drop(index);
            if let Err(error) = planned {
                writer.discard();
                if fresh {
                    discard_fresh(&run_dir);
                }
                return Err(error);
            }
            if fresh && !writes {
                writer.discard();
                discard_fresh(&run_dir);
                return Ok(base_summary);
            }
            let sha256 = writer.finish()?;
            let active = match run.take() {
                Some(active) => active,
                None => self.lt_create_run(&run_id, &run_dir, kind, fingerprint, total_units, &base_summary, inputs_sha256.as_deref())?,
            };
            {
                let _writer = self.lock_trial_work()?;
                let recorded: Value = projection(self.query(ADD_SEGMENT, json!({
                    "id": format!("~{}", active.run_id), "segment": segment, "file": format!("~{name}"),
                    "sha256": format!("~{sha256}"), "first_unit": first_unit, "now": now_ms(),
                }))?, "library_transfer_segment")?;
                if recorded["library_transfer_segment"] != true {
                    // A chunk request that failed earlier committed after all: re-plan from it.
                    drop(_writer);
                    run = Some(self.lt_run_by_id(&active.run_id)?.filter(|run| run.applied_units > first_unit)
                        .ok_or_else(|| refused("the library metadata run changed in another process; nothing more was written"))?);
                    replans += 1;
                    if replans > MAX_REPLANS {
                        return Err(refused("the library metadata run changed in another process; nothing more was written"));
                    }
                    continue;
                }
            }
            let journal = run_dir.join("journal.jsonl");
            let (_, offsets) = segment_index(&path, &sha256)?;
            let mut summary = active.summary.clone();
            let mut stale = false;
            for offset in offsets {
                let chunk = segment_chunk(&path, offset)?;
                if let Some(next) = &chunk.summary {
                    summary = next.clone();
                }
                let checkpoint = json!({
                    "id": format!("~{}", active.run_id), "start": chunk.first_unit, "end": chunk.end_unit,
                    "segment": segment, "summary": summary,
                });
                let outcome = match self.lt_apply(Some(&checkpoint), &chunk, now_ms()) {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        // The commit state of a failed request is read back from the checkpoint. A
                        // request that may still commit later cannot double-apply: chunks and new
                        // segments both compare-and-set the checkpoint (applied units, segment).
                        let current = self.lt_run_by_id(&active.run_id)?;
                        if current.as_ref().is_some_and(|run| run.applied_units == chunk.end_unit) {
                            invalidate_memory(&chunk);
                            ChunkOutcome { applied: true, run_ok: true, stale_ops: Vec::new(), stale_sets: Vec::new() }
                        } else {
                            last_error = Some(error);
                            ChunkOutcome { applied: false, run_ok: true, stale_ops: Vec::new(), stale_sets: Vec::new() }
                        }
                    }
                };
                if outcome.applied {
                    append_line(&journal, &json!({
                        "segment": segment, "first_unit": chunk.first_unit, "end_unit": chunk.end_unit,
                        "ops": chunk.ops.len(), "observations": chunk.obs.len(), "committed_at_ms": now_ms(),
                    }));
                    continue;
                }
                if !outcome.run_ok {
                    return Err(refused("the library metadata run changed in another process; nothing more was written"));
                }
                append_line(&journal, &json!({
                    "segment": segment, "stale_at_unit": chunk.first_unit, "stale_ops": outcome.stale_ops.len(),
                    "stale_sets": outcome.stale_sets.len(), "request_error": last_error, "observed_at_ms": now_ms(),
                }));
                stale = true;
                break;
            }
            run = Some(self.lt_run_by_id(&active.run_id)?.ok_or("The library metadata run record disappeared")?);
            if stale {
                replans += 1;
                if replans > MAX_REPLANS {
                    let applied = run.as_ref().map_or(0, |run| run.applied_units);
                    let reason = last_error.take().map_or_else(
                        || "library records kept changing while this run wrote them".to_owned(),
                        |error| format!("the store did not accept the write ({error})"),
                    );
                    return Err(refused(format!(
                        "{reason}; the run stopped after {applied} of {total_units} steps. \
                         Repeat the same action to resume it. Records: {}", active.run_dir
                    )));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lt_create_run(
        &self, run_id: &str, run_dir: &Path, kind: &str, fingerprint: &str, total_units: usize, summary: &Value,
        inputs_sha256: Option<&str>,
    ) -> Result<RunRecord, String> {
        let _writer = self.lock_trial_work()?;
        // WP-0372: the summary's text (the bundle path) travels guarded; CREATE_RUN strips it.
        let mut summary = summary.clone();
        guard_leaves(&mut summary, TRANSFER_SUMMARY_TEXT);
        let created: Value = projection(self.query(&with_text(CREATE_RUN), json!({
            "id": format!("~{run_id}"), "kind": kind, "fingerprint": format!("~{fingerprint}"),
            "total_units": total_units, "run_dir": format!("~{}", run_dir.to_string_lossy()),
            "inputs_sha256": inputs_sha256.map(|sha| format!("~{sha}")), "summary": summary, "now": now_ms(),
        }))?, "library_transfer_run_created")?;
        if created["library_transfer_run_created"] != true {
            return Err(refused("another library metadata run started at the same time; nothing was changed"));
        }
        drop(_writer);
        self.lt_run_by_id(run_id)?.ok_or_else(|| "The library metadata run record was not saved".into())
    }

    fn lt_run_by_id(&self, run_id: &str) -> Result<Option<RunRecord>, String> {
        let value = self.query(RUN_BY_ID, json!({"id": format!("~{run_id}")}))?.pop().unwrap_or(Value::Null);
        serde_json::from_value(value).map_err(|error| format!("Invalid library transfer run: {error}"))
    }

    fn lt_finish(&self, run: &RunRecord) -> Result<Value, String> {
        {
            let _writer = self.lock_trial_work()?;
            let finished: Value = projection(self.query(FINISH_RUN, json!({
                "id": format!("~{}", run.run_id), "now": now_ms(),
            }))?, "library_transfer_finished")?;
            if finished["library_transfer_finished"] != true {
                return Err(refused("the library metadata run changed in another process"));
            }
        }
        let receipt = json!({
            "run_id": run.run_id, "kind": run.kind, "fingerprint": run.fingerprint, "status": "complete",
            "total_units": run.total_units, "applied_units": run.applied_units, "segments": run.segments,
            "inputs_sha256": run.inputs_sha256, "summary": run.summary, "completed_at_ms": now_ms(),
        });
        let text = serde_json::to_string_pretty(&receipt).map_err(|error| error.to_string())?;
        let _ = crate::persistence::atomic_write_text(&PathBuf::from(&run.run_dir).join("receipt.json"), &format!("{text}\n"));
        Ok(run.summary.clone())
    }

    fn lt_apply(&self, checkpoint: Option<&Value>, chunk: &Chunk, now: i64) -> Result<ChunkOutcome, String> {
        let mut run = checkpoint.cloned().unwrap_or(Value::Null);
        if let Some(summary) = run.get_mut("summary") { guard_leaves(summary, TRANSFER_SUMMARY_TEXT); }
        let params = json!({
            "ops": chunk.ops.iter().map(Op::wire).collect::<Vec<_>>(),
            "sets": chunk.sets.iter().map(SetGuard::wire).collect::<Vec<_>>(),
            "obs": chunk.obs.iter().map(|path| format!("~{path}")).collect::<Vec<_>>(),
            "obs_extra": chunk.obs_extra.iter().map(|(key, path)| json!([format!("~{key}"), format!("~{path}")])).collect::<Vec<_>>(),
            "run": run,
            "now": now,
        });
        let mut attempt = 0;
        loop {
            let result = {
                let _writer = self.lock_trial_work()?;
                self.query(&with_text(APPLY_CHUNK), params.clone())
            };
            match result {
                Ok(results) => {
                    let outcome: ChunkOutcome = projection(results, "library_transfer_chunk")?;
                    if outcome.applied {
                        invalidate_memory(chunk);
                    }
                    return Ok(outcome);
                }
                Err(error) if error.contains("conflicted") && attempt < MAX_CONFLICT_RETRIES => {
                    attempt += 1;
                    std::thread::sleep(Duration::from_millis(100 * attempt as u64));
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn lt_classify(&self, ops: &[Op]) -> Result<Vec<bool>, String> {
        let mut holds = Vec::with_capacity(ops.len());
        for batch in ops.chunks(READ_BATCH) {
            let result: Value = projection(self.query(CLASSIFY, json!({
                "ops": batch.iter().map(Op::wire).collect::<Vec<_>>(),
            }))?, "library_transfer_holds")?;
            let values: Vec<bool> = serde_json::from_value(result["library_transfer_holds"].clone())
                .map_err(|error| format!("Invalid SurrealDB guard result: {error}"))?;
            holds.extend(values);
        }
        Ok(holds)
    }

    // --------------------------------------------------------------------------------------------
    // Reads

    /// Typed stored fields of each record (`None` for a missing record), in request order. With a
    /// field list the projection is static (about 0.1 s per 2,000 library items).
    fn lt_read_records(&self, keys: &[Key], fields: Option<&[&str]>) -> Result<Vec<Option<Vec<(String, String, Value)>>>, String> {
        let statement = fields.map(|fields| {
            let columns: Vec<String> = fields.iter().map(|field| format!("[type::of({field}), {field}] AS {field}")).collect();
            format!(
                "LET $recs = $reqs.map(|$q| type::record($q.t, IF $q.k[0] = 'uuid' {{ <uuid> string::slice($q.k[1], 1) }} \
                 ELSE {{ string::slice($q.k[1], 1) }}));\n\
                 RETURN {{ library_transfer_rows: (SELECT <string> record::id(id) AS key, type::of(record::id(id)) AS kind, {} FROM $recs) }};",
                columns.join(", ")
            )
        });
        let mut rows = Vec::with_capacity(keys.len());
        for batch in keys.chunks(READ_BATCH) {
            let reqs: Vec<Value> = batch.iter().map(|key| json!({"t": key.table, "k": key.wire()})).collect();
            let Some((statement, fields)) = statement.as_deref().zip(fields) else {
                let result: Value = projection(self.query(READ_RECORDS, json!({"reqs": reqs, "fields": Value::Null}))?, "library_transfer_rows")?;
                let page: Vec<Option<Vec<(String, String, Value)>>> = serde_json::from_value(result["library_transfer_rows"].clone())
                    .map_err(|error| format!("Invalid SurrealDB records: {error}"))?;
                if page.len() != batch.len() {
                    return Err("SurrealDB returned an incomplete record batch".into());
                }
                rows.extend(page);
                continue;
            };
            let result: Value = projection(self.query(statement, json!({"reqs": reqs}))?, "library_transfer_rows")?;
            let found = result["library_transfer_rows"].as_array().ok_or("SurrealDB did not return the requested records")?;
            let mut by_key: HashMap<(bool, String), Vec<(String, String, Value)>> = HashMap::new();
            for row in found {
                let key = row["key"].as_str().ok_or("Invalid SurrealDB record key")?.to_owned();
                let typed = fields.iter().map(|field| {
                    let kind = row[*field][0].as_str().ok_or("Invalid SurrealDB typed field")?.to_owned();
                    Ok::<_, String>((field.to_string(), kind, row[*field][1].clone()))
                }).collect::<Result<Vec<_>, _>>()?;
                by_key.insert((row["kind"] == "uuid", key), typed);
            }
            rows.extend(batch.iter().map(|key| by_key.remove(&(key.uuid, key.key.clone()))));
        }
        Ok(rows)
    }

    /// Loads the records not loaded yet (a record kept from an earlier chunk keeps its planned state).
    fn lt_load_keys(&self, model: &mut Model, keys: Vec<Key>, fields: Option<&[&str]>) -> Result<(), String> {
        let mut seen = HashSet::new();
        let keys: Vec<Key> = keys.into_iter().filter(|key| model.slot(key).is_none() && seen.insert(key.clone())).collect();
        let rows = self.lt_read_records(&keys, fields)?;
        for (key, row) in keys.into_iter().zip(rows) {
            model.load(key, row.map(typed_row), fields.is_none());
        }
        Ok(())
    }

    fn lt_table_rows(&self, table: &str) -> Result<Vec<(Key, Row)>, String> {
        let mut rows = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<TypedPageRow> = first_rows(self.query(TABLE_PAGE, json!({
                "table": table, "cursor": cursor, "limit": SCAN_PAGE,
            }))?)?;
            let complete = page.len() < SCAN_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            for row in page {
                if row.kind != "uuid" && row.kind != "string" {
                    return Err(refused(format!("{table} has a record key this transfer cannot address; nothing was changed")));
                }
                rows.push((Key { table: table.into(), uuid: row.kind == "uuid", key: row.key }, typed_row(row.fields)));
            }
            if complete || cursor.is_none() {
                return Ok(rows);
            }
        }
    }

    fn lt_load_table(&self, model: &mut Model, table: &str) -> Result<(), String> {
        for (key, row) in self.lt_table_rows(table)? {
            model.load(key, Some(row), true);
        }
        model.rows.entry(table.to_owned()).or_default();
        model.complete_tables.insert(table.to_owned());
        Ok(())
    }

    /// Every stored availability observation by path, read by one primary-key scan (about 1 s for
    /// 68k rows). Undo invalidates these paths again instead of restoring the rows.
    fn lt_observation_index(&self) -> Result<ObservationIndex, String> {
        let mut index = ObservationIndex::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<Value> = first_rows(self.query(OBSERVATION_ROWS_PAGE, json!({
                "cursor": cursor, "limit": OBSERVATION_PAGE,
            }))?)?;
            let complete = page.len() < OBSERVATION_PAGE;
            cursor = page.last().and_then(|row| row["cursor"].as_str()).map(str::to_owned);
            for mut row in page {
                let Some(path) = row["path"].as_str().map(str::to_owned) else { continue };
                let record = row["id"].as_str().unwrap_or_default();
                let key = record.strip_prefix("media_availability_observation:").unwrap_or(record)
                    .trim_start_matches('⟨').trim_end_matches('⟩').to_owned();
                let keyed = key == Key::hashed("media_availability_observation", &[&path]).key;
                if let Some(fields) = row.as_object_mut() {
                    fields.remove("cursor");
                }
                index.entry(path).or_default().push((key, keyed, row.to_string().into_boxed_str()));
            }
            if complete || cursor.is_none() {
                return Ok(index);
            }
        }
    }

    /// SQLite `list_items_under_roots` for one root: every library item whose media path is under
    /// it, newest first.
    fn lt_items_under_root(&self, root: &str) -> Result<Vec<LibraryItem>, String> {
        let statement = format!(
            "SELECT id AS cursor, {MEDIA_COLUMNS} FROM library_item \
             WHERE ($cursor = NULL OR id > $cursor) AND vv_id != NONE LIMIT $limit;"
        );
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<PagedItem> = first_rows(self.query(&statement, json!({"cursor": cursor, "limit": SCAN_PAGE}))?)?;
            let complete = page.len() < SCAN_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            items.extend(page.into_iter().map(|row| row.item).filter(|item| library::path_is_under_root(&item.media_path, root)));
            if complete || cursor.is_none() {
                break;
            }
        }
        items.sort_by(|left, right| right.created_at_ms.cmp(&left.created_at_ms).then_with(|| left.id.cmp(&right.id)));
        Ok(items)
    }

    /// SQLite `media_path LIKE '<prefix>%'` (ASCII case-insensitive prefix) over every library item.
    fn lt_fallback_rows(&self, prefix: &str) -> Result<Vec<(Key, String)>, String> {
        #[derive(Deserialize)]
        struct PathRow {
            cursor: String,
            vv_id: Option<String>,
            media_path: Option<String>,
        }
        let mut rows = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<PathRow> = first_rows(self.query(ITEM_PATH_PAGE, json!({"cursor": cursor, "limit": SCAN_PAGE}))?)?;
            let complete = page.len() < SCAN_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            for row in page {
                let (Some(id), Some(media_path)) = (row.vv_id, row.media_path) else { continue };
                let matches = media_path.len() >= prefix.len()
                    && media_path.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes());
                if matches {
                    rows.push((Key::id(T_ITEM, &id), media_path));
                }
            }
            if complete || cursor.is_none() {
                // SQLite answered this query from `idx_library_item_media_path` (COLLATE NOCASE),
                // so it processed rows in ASCII-case-folded path order.
                rows.sort_by(|(left_key, left), (right_key, right)| {
                    left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()).then_with(|| left_key.key.cmp(&right_key.key))
                });
                return Ok(rows);
            }
        }
    }

    // --------------------------------------------------------------------------------------------
    // Planners: replay the SQLite loops from `first_unit` over the current state, one chunk at a time.

    fn lt_plan_import(
        &self, bundle: &VideoLibraryBundleFile, first_unit: usize, now: i64, emit: &mut Emit<'_>,
    ) -> Result<(), String> {
        let libraries = bundle.libraries.len();
        let active_unit = libraries;
        let first_subscription = libraries + 1;
        let first_item = first_subscription + bundle.youtube_subscriptions.len();
        let mut model = Model::default();
        let mut builder = ChunkBuilder::new(emit);
        if first_unit < first_item {
            for table in [T_LIBRARY, T_SUBSCRIPTION, T_GROUP, T_MEMBER] {
                self.lt_load_table(&mut model, table)?;
            }
            self.lt_load_keys(&mut model, vec![Key::id(T_META, ACTIVE_LIBRARY_KEY)], None)?;
            for unit in first_unit..first_item {
                if unit < first_subscription {
                    builder.begin(&mut model, unit, 0, SMALL_CHUNK_UNITS)?;
                    if unit == active_unit {
                        plan_active_library(&mut model, bundle.active_video_library_id.as_deref())?;
                    } else {
                        plan_library(&mut model, &bundle.libraries[unit], now)?;
                    }
                } else {
                    builder.begin(&mut model, unit, 1, SMALL_CHUNK_UNITS)?;
                    plan_subscription(&mut model, &bundle.youtube_subscriptions[unit - first_subscription], now)?;
                }
            }
            builder.close(&mut model, first_item)?;
        }
        let item_start = first_unit.max(first_item) - first_item;
        let pending = &bundle.library_items[item_start..];
        // A record imported twice keeps its planned state between chunks; others are dropped.
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for item in pending {
            *counts.entry(item.id.as_str()).or_default() += 1;
        }
        let keep: HashSet<Key> = counts.into_iter().filter(|(_, count)| *count > 1).map(|(id, _)| Key::id(T_ITEM, id)).collect();
        for (slice_index, slice) in pending.chunks(ITEM_CHUNK_UNITS).enumerate() {
            let slice_start = first_item + item_start + slice_index * ITEM_CHUNK_UNITS;
            self.lt_load_keys(&mut model, slice.iter().map(|item| Key::id(T_ITEM, &item.id)).collect(), Some(&ITEM_FIELDS[..]))?;
            for (offset, item) in slice.iter().enumerate() {
                builder.begin(&mut model, slice_start + offset, 2, ITEM_CHUNK_UNITS)?;
                plan_import_item(&mut model, &mut builder.obs, item)?;
            }
            builder.close(&mut model, slice_start + slice.len())?;
            model.evict(T_ITEM, &keep);
        }
        Ok(())
    }

    fn lt_plan_transfer(
        &self, inputs: &TransferInputs, base: &Value, first_unit: usize, now: i64, emit: &mut Emit<'_>,
    ) -> Result<(), String> {
        let mut model = Model::default();
        let mut builder = ChunkBuilder::new(emit);
        let item_start = first_unit.min(inputs.items.len());
        let keep = HashSet::new();
        for (slice_index, slice) in inputs.items[item_start..].chunks(ITEM_CHUNK_UNITS).enumerate() {
            let slice_start = item_start + slice_index * ITEM_CHUNK_UNITS;
            if !inputs.copy {
                self.lt_load_keys(&mut model, slice.iter().map(|item| Key::id(T_ITEM, &item.id)).collect(), Some(&ITEM_FIELDS[..]))?;
            }
            for (offset, listed) in slice.iter().enumerate() {
                builder.begin(&mut model, slice_start + offset, 2, ITEM_CHUNK_UNITS)?;
                let target_path = library::replace_root_prefix(&listed.media_path, &inputs.source_root, &inputs.target_root);
                if inputs.copy {
                    let item = listed.item.as_ref().ok_or("The recorded copy listing is incomplete")?;
                    let new_id = Uuid::new_v4().to_string();
                    let key = Key::id(T_ITEM, &new_id);
                    model.load(key.clone(), None, false);
                    model.create(&key, inserted_item_row(item, &new_id, &target_path, None))?;
                    builder.obs.add(&target_path);
                } else {
                    let key = Key::id(T_ITEM, &listed.id);
                    if model.exists(&key)? {
                        let width = model.get(&key, "width")?;
                        let height = model.get(&key, "height")?;
                        let codec = model.get(&key, "video_codec")?;
                        let source_uri = model.get(&key, "source_uri")?;
                        let source_type = model.get(&key, "source_type")?;
                        let flag = youtube_video_candidate(text_of(&source_uri), text_of(&source_type), &target_path, &width, &height, &codec);
                        model.set(&key, "media_path", Typed::text(&target_path))?;
                        model.set(&key, "thumbnail_path", Typed::null())?;
                        model.set(&key, "youtube_video_candidate", Typed::int(flag))?;
                    }
                    // SQLite invalidated both paths whether or not its UPDATE matched a row.
                    builder.obs.rewrite(&listed.media_path, &target_path);
                }
            }
            builder.close(&mut model, slice_start + slice.len())?;
            model.evict(T_ITEM, &keep);
        }
        if inputs.include_subscriptions && first_unit <= inputs.items.len() {
            self.lt_load_table(&mut model, T_SUBSCRIPTION)?;
            builder.begin(&mut model, inputs.items.len(), 1, SMALL_CHUNK_UNITS)?;
            let rows = model.find(T_SUBSCRIPTION, "library_id", &inputs.source_library_id)?;
            for key in &rows {
                model.set(key, "library_id", Typed::id(&inputs.target_library_id))?;
                model.set(key, "updated_at_ms", Typed::int(now))?;
            }
            let mut summary = base.clone();
            summary["subscriptions_moved"] = json!(rows.len());
            builder.summary = Some(summary);
            builder.close(&mut model, inputs.items.len() + 1)?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------------------------------------
// Unit planners (SQLite semantics)

/// SQLite `upsert_video_library` with `set_active: false`.
fn plan_library(model: &mut Model, row: &video_libraries::VideoLibraryRow, now: i64) -> Result<(), String> {
    let name = video_libraries::normalize_library_name(row.name.clone()).map_err(|error| error.to_string())?;
    let root = video_libraries::normalize_library_root(row.root_path.clone()).map_err(|error| error.to_string())?;
    let root_text = root.to_string_lossy().to_string();
    let id = Some(row.id.trim()).filter(|id| !id.is_empty()).map(ToOwned::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let by_id = model.find(T_LIBRARY, "vv_id", &id)?;
    let by_root = model.find(T_LIBRARY, "root_path", &root_text)?;
    if by_id.len() > 1 || by_root.len() > 1 {
        return Err(refused("more than one video library uses this root folder"));
    }
    match (by_id.first(), by_root.first()) {
        (Some(existing), Some(other)) if existing != other => {
            return Err("database error: UNIQUE constraint failed: video_library.root_path".into());
        }
        (Some(existing), _) => {
            model.set(existing, "name", Typed::text(&name))?;
            model.set(existing, "root_path", Typed::text(&root_text))?;
            model.set(existing, "active", Typed::int(1))?;
            model.set(existing, "updated_at_ms", Typed::int(now))?;
        }
        (None, Some(existing)) => {
            model.set(existing, "name", Typed::text(&name))?;
            model.set(existing, "active", Typed::int(1))?;
            model.set(existing, "updated_at_ms", Typed::int(now))?;
        }
        (None, None) => {
            let key = Key::hashed(T_LIBRARY, &[&id]);
            if model.slot(&key).is_none() {
                model.load(key.clone(), None, false);
            }
            let mut content = Row::new();
            content.insert("vv_id".into(), Typed::id(&id));
            content.insert("name".into(), Typed::text(&name));
            content.insert("root_path".into(), Typed::text(&root_text));
            content.insert("active".into(), Typed::int(1));
            content.insert("kind".into(), Typed::text("custom"));
            content.insert("created_at_ms".into(), Typed::int(now));
            content.insert("updated_at_ms".into(), Typed::int(now));
            model.create(&key, content)?;
        }
    }
    let saved = model.find(T_LIBRARY, "root_path", &root_text)?;
    let saved = saved.first().ok_or_else(|| refused("failed to load video library"))?.clone();
    let saved_id = text_of(&model.get(&saved, "vv_id")?).to_owned();
    let meta = Key::id(T_META, ACTIVE_LIBRARY_KEY);
    if !model.exists(&meta)? {
        set_active_meta(model, &meta, &saved_id)?;
    }
    Ok(())
}

fn set_active_meta(model: &mut Model, meta: &Key, id: &str) -> Result<(), String> {
    if model.exists(meta)? {
        model.set(meta, "value", Typed::text(id))
    } else {
        let mut content = Row::new();
        content.insert("key".into(), Typed::text(ACTIVE_LIBRARY_KEY));
        content.insert("value".into(), Typed::text(id));
        model.create(meta, content)
    }
}

/// SQLite: `get_video_library_by_id` then `set_active_video_library`.
fn plan_active_library(model: &mut Model, active_id: Option<&str>) -> Result<(), String> {
    let Some(active_id) = active_id else { return Ok(()) };
    let found = model.find(T_LIBRARY, "vv_id", active_id)?;
    let Some(library) = found.first().cloned() else { return Ok(()) };
    if !model.get(&library, "active")?.is_one() {
        return Err(refused(format!("video library is disabled: {active_id}")));
    }
    set_active_meta(model, &Key::id(T_META, ACTIVE_LIBRARY_KEY), active_id)
}

/// SQLite `upsert_youtube_subscription` (`upsert_youtube_subscription_conn` plus the group
/// memberships; no saved session is written or removed).
fn plan_subscription(model: &mut Model, row: &subscriptions::YoutubeSubscriptionRow, now: i64) -> Result<(), String> {
    let normalized = subscriptions::normalize_copied_upsert(YoutubeSubscriptionUpsert {
        id: Some(row.id.clone()),
        title: row.title.clone(),
        source_url: row.source_url.clone(),
        folder_map: Some(row.folder_map.clone()),
        output_dir_override: row.output_dir_override.clone(),
        library_id: row.library_id.clone(),
        use_browser_cookies: row.use_browser_cookies,
        browser_cookie_source: row.browser_cookie_source.clone(),
        auth_session_input: None,
        clear_auth_session: false,
        active: row.active,
        preset_id: row.preset_id.clone(),
        group_ids: row.group_ids.clone(),
        refresh_interval_minutes: Some(row.refresh_interval_minutes),
    }).map_err(|error| error.to_string())?;
    if let Some(library_id) = normalized.library_id.as_deref() {
        let found = model.find(T_LIBRARY, "vv_id", library_id)?;
        let active = match found.first().cloned() {
            Some(library) => model.get(&library, "active")?.is_one(),
            None => false,
        };
        if !active {
            return Err(refused(format!("video library not found or disabled: {library_id}")));
        }
    }
    let url = normalized.source_url.as_str();
    let deleted = |model: &mut Model, key: &Key| -> Result<bool, String> {
        Ok(model.get(key, "source_status")?.text_value() == Some("deleted"))
    };
    let mut updated_existing = false;
    if let Some(id) = normalized.id.as_deref() {
        if let Some(key) = model.find(T_SUBSCRIPTION, "vv_id", id)?.first().cloned() {
            if model.find(T_SUBSCRIPTION, "source_url", url)?.iter().any(|other| other != &key) {
                return Err("database error: UNIQUE constraint failed: youtube_subscription.source_url".into());
            }
            let old_url = model.get(&key, "source_url")?;
            let url_changed = old_url.text_value() != Some(url);
            let status = model.get(&key, "source_status")?;
            if status.text_value() == Some("unavailable") && url_changed {
                model.set(&key, "source_status", Typed::text("normal"))?;
                model.set(&key, "source_status_changed_at_ms", Typed::int(now))?;
                model.set(&key, "source_status_change_source", Typed::text("url_edit"))?;
            }
            if url_changed {
                model.set(&key, "consecutive_failures", Typed::int(0))?;
                for field in ["last_error_at_ms", "last_error_message", "next_allowed_refresh_at_ms"] {
                    model.set(&key, field, Typed::null())?;
                }
            }
            let was_deleted = status.text_value() == Some("deleted");
            model.set(&key, "title", Typed::text(&normalized.title))?;
            model.set(&key, "source_url", Typed::text(url))?;
            model.set(&key, "folder_map", Typed::text(&normalized.folder_map))?;
            model.set(&key, "output_dir_override", Typed::opt_text(normalized.output_dir_override.as_deref()))?;
            model.set(&key, "library_id", Typed::opt_id(normalized.library_id.as_deref()))?;
            model.set(&key, "browser_cookie_source", Typed::opt_text(normalized.browser_cookie_source.as_deref()))?;
            model.set(&key, "use_browser_cookies", Typed::int(i64::from(normalized.use_browser_cookies)))?;
            model.set(&key, "active", Typed::int(if was_deleted { 0 } else { i64::from(normalized.active) }))?;
            model.set(&key, "preset_id", Typed::opt_id(normalized.preset_id.as_deref()))?;
            model.set(&key, "refresh_interval_minutes", Typed::int(normalized.refresh_interval_minutes))?;
            model.set(&key, "updated_at_ms", Typed::int(now))?;
            updated_existing = true;
        }
    }
    if !updated_existing {
        if let Some(key) = model.find(T_SUBSCRIPTION, "source_url", url)?.first().cloned() {
            let was_deleted = deleted(model, &key)?;
            let library = match normalized.library_id.as_deref() {
                Some(library_id) => Typed::id(library_id),
                None => model.get(&key, "library_id")?,
            };
            model.set(&key, "title", Typed::text(&normalized.title))?;
            model.set(&key, "folder_map", Typed::text(&normalized.folder_map))?;
            model.set(&key, "output_dir_override", Typed::opt_text(normalized.output_dir_override.as_deref()))?;
            model.set(&key, "library_id", library)?;
            model.set(&key, "browser_cookie_source", Typed::opt_text(normalized.browser_cookie_source.as_deref()))?;
            model.set(&key, "use_browser_cookies", Typed::int(i64::from(normalized.use_browser_cookies)))?;
            model.set(&key, "active", Typed::int(if was_deleted { 0 } else { i64::from(normalized.active) }))?;
            model.set(&key, "preset_id", Typed::opt_id(normalized.preset_id.as_deref()))?;
            model.set(&key, "refresh_interval_minutes", Typed::int(normalized.refresh_interval_minutes))?;
            model.set(&key, "updated_at_ms", Typed::int(now))?;
        } else {
            let id = normalized.id.clone().unwrap_or_else(|| Uuid::new_v4().to_string());
            let key = Key::id(T_SUBSCRIPTION, &id);
            if model.slot(&key).is_none() {
                model.load(key.clone(), None, false);
            }
            let mut content = Row::new();
            content.insert("vv_id".into(), Typed::id(&id));
            content.insert("title".into(), Typed::text(&normalized.title));
            content.insert("source_url".into(), Typed::text(url));
            content.insert("folder_map".into(), Typed::text(&normalized.folder_map));
            content.insert("output_dir_override".into(), Typed::opt_text(normalized.output_dir_override.as_deref()));
            content.insert("library_id".into(), Typed::opt_id(normalized.library_id.as_deref()));
            content.insert("browser_cookie_source".into(), Typed::opt_text(normalized.browser_cookie_source.as_deref()));
            content.insert("use_browser_cookies".into(), Typed::int(i64::from(normalized.use_browser_cookies)));
            content.insert("active".into(), Typed::int(i64::from(normalized.active)));
            content.insert("preset_id".into(), Typed::opt_id(normalized.preset_id.as_deref()));
            content.insert("refresh_interval_minutes".into(), Typed::int(normalized.refresh_interval_minutes));
            content.insert("consecutive_failures".into(), Typed::int(0));
            content.insert("created_at_ms".into(), Typed::int(now));
            content.insert("updated_at_ms".into(), Typed::int(now));
            content.insert("source_status".into(), Typed::text("normal"));
            for field in [
                "last_queued_at_ms", "last_error_at_ms", "next_allowed_refresh_at_ms", "last_checked_at_ms",
                "upstream_total", "last_new_found", "last_refresh_queued", "last_error_message",
                "source_status_changed_at_ms", "source_status_change_source",
            ] {
                content.insert(field.into(), Typed::null());
            }
            model.create(&key, content)?;
        }
    }
    let saved = model.find(T_SUBSCRIPTION, "source_url", url)?;
    let saved = saved.first().ok_or_else(|| refused("failed to load saved subscription"))?.clone();
    let subscription_id = text_of(&model.get(&saved, "vv_id")?).to_owned();
    // SQLite `set_subscription_group_memberships_conn`: drop every membership, then add one per
    // distinct existing group.
    for member in model.find(T_MEMBER, "subscription_id", &subscription_id)? {
        model.delete(&member)?;
    }
    let mut seen = HashSet::new();
    for group in &normalized.group_ids {
        let group = group.trim();
        if group.is_empty() || !seen.insert(group.to_owned()) {
            continue;
        }
        if model.find(T_GROUP, "vv_id", group)?.is_empty() {
            continue;
        }
        let key = Key::hashed(T_MEMBER, &[&subscription_id, group]);
        if model.slot(&key).is_none() {
            model.load(key.clone(), None, false);
        }
        if model.exists(&key)? {
            continue;
        }
        let mut content = Row::new();
        content.insert("subscription_id".into(), Typed::id(&subscription_id));
        content.insert("group_id".into(), Typed::id(group));
        content.insert("created_at_ms".into(), Typed::int(now));
        model.create(&key, content)?;
    }
    Ok(())
}

/// SQLite `upsert_item_metadata`.
fn plan_import_item(model: &mut Model, obs: &mut Observations, item: &LibraryItem) -> Result<(), String> {
    let key = Key::id(T_ITEM, &item.id);
    if model.exists(&key)? {
        let previous = model.get(&key, "media_path")?;
        let row = inserted_item_row(item, &item.id, &item.media_path, item.thumbnail_path.as_deref());
        for field in ITEM_FIELDS {
            model.set(&key, field, row.get(field).cloned().unwrap_or_else(Typed::none))?;
        }
        match previous.text_value() {
            Some(previous) => obs.rewrite(previous, &item.media_path),
            None => obs.single(&item.media_path),
        }
    } else {
        model.create(&key, inserted_item_row(item, &item.id, &item.media_path, item.thumbnail_path.as_deref()))?;
        obs.single(&item.media_path);
    }
    Ok(())
}
