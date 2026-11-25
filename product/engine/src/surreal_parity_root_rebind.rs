//! WP-0353 command parity (root_rebind): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_root_rebind.rs`.
//!
//! The SQLite build records a rebind in a schema-v4 receipt whose database backup is a verified
//! SQLite copy. This build writes schema-v5 receipts into the same receipts folder, still readable
//! by the unchanged `root_rebind_status` command. Their database backup is a hashed export of
//! exactly the SurrealDB records the rebind changes, next to the same verified copies of the
//! feature storage roots and root aliases configs that the SQLite build keeps.
//!
//! The SQLite surfaces are rebound unchanged: video library roots, YouTube and Instagram folder
//! overrides, queued download destinations (`params_json.output_dir`), the feature `video_root`
//! and the root alias. Media paths stay historical and resolve through the alias. The SurrealDB
//! worker tickets add projections of those rows: a copied download is bound to a hash of its
//! parameters, and a copied YouTube refresh plan holds its parameter hash, destination and the
//! subscription's folder override. They are rebound in the same transaction as their job, so
//! every queued job stays claimable; one stale digest would otherwise stop its download lane.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, MutexGuard,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::paths::AppPaths;
use crate::root_rebind::{
    self, RootIdentityEvidence, RootRebindDryRun, RootRebindReceipt, RootRebindRowChange,
};
use crate::surreal_copy_destination::copied_destination_binding;
use crate::surreal_trial::SurrealTrial;
use crate::{config, persistence, EngineError, Result};

/// Receipt schema written by the SurrealDB build. Schema 4 is the SQLite build's.
pub const SURREAL_ROOT_REBIND_RECEIPT_SCHEMA_VERSION: u32 = 5;
const STORE_ROWS_FORMAT: &str = "voxvulgi.root_rebind.surreal_rows.v1";
const STORE_ROWS_FILE: &str = "surreal_rows.json";
/// The v5 receipt keeps the v4 `backup` object (so `root_rebind_status` still parses it); its
/// SQLite fields state that no SQLite backup exists.
const SQLITE_NOT_USED: &str = "not_applicable_surrealdb";

const FEATURE_SURFACE: &str = "feature_storage_roots";
const TICKET: &str = "trial_worker_ticket";
const TICKET_DIGEST: &str = "copied_destination_sha256";
const PLAN_PARAMS: &str = "legacy_youtube_refresh.params_sha256";
const PLAN_OUTPUT: &str = "legacy_youtube_refresh.output_dir";
const PLAN_SNAPSHOT: &str = "legacy_youtube_refresh.source_snapshot.output_dir_override";
const STORE_FIELDS: [(&str, &str); 8] = [
    ("video_library", "root_path"),
    ("youtube_subscription", "output_dir_override"),
    ("instagram_subscription", "output_dir_override"),
    ("job", "params_json"),
    (TICKET, TICKET_DIGEST),
    (TICKET, PLAN_PARAMS),
    (TICKET, PLAN_OUTPUT),
    (TICKET, PLAN_SNAPSHOT),
];

const JOB_PAGE: usize = 2_000;
const LIBRARY_PAGE: usize = 5_000;
const FIELD_PAGE: usize = 1_000;
const EXPORT_PAGE: usize = 500;
/// The server refuses request bodies above 4 MiB; a write page stays well below it.
const WRITE_BUDGET_BYTES: usize = 1_500_000;
const WRITE_PAGE_OPS: usize = 1_000;
const MAX_LISTED_JOBS: usize = 20;

const PATH_COLUMNS: &str = r#"
SELECT vv_id AS row_id, <string> record::id(id) AS key, type::is_uuid(record::id(id)) AS key_uuid,
    root_path AS value FROM video_library WHERE root_path != NONE AND root_path != NULL;
SELECT vv_id AS row_id, <string> record::id(id) AS key, type::is_uuid(record::id(id)) AS key_uuid,
    output_dir_override AS value FROM youtube_subscription
    WHERE output_dir_override != NONE AND output_dir_override != NULL;
SELECT vv_id AS row_id, <string> record::id(id) AS key, type::is_uuid(record::id(id)) AS key_uuid,
    output_dir_override AS value FROM instagram_subscription
    WHERE output_dir_override != NONE AND output_dir_override != NULL;
"#;

const QUEUED_JOBS: &str = r#"
SELECT id AS cursor, vv_id AS row_id, <string> record::id(id) AS key,
    type::is_uuid(record::id(id)) AS key_uuid, params_json
FROM job WHERE ($cursor = NULL OR id > $cursor) AND status = 'queued' ORDER BY cursor LIMIT $limit;
"#;

const RUNNING_JOBS: &str = r#"
SELECT vv_id AS job_id, type, params_json, created_at_ms FROM job WHERE status = 'running'
ORDER BY created_at_ms, job_id;
"#;

/// Primary-key range pages: one pass over the 163k-row library takes about two seconds.
const LIBRARY_PATHS: &str = r#"
SELECT id AS cursor, media_path FROM library_item WHERE $cursor = NULL OR id > $cursor
ORDER BY cursor LIMIT $limit;
"#;

const TICKETS_BY_KEY: &str = r#"
SELECT <string> record::id(id) AS key, attempt_no, copied_destination_sha256
FROM $keys.map(|$k| type::record('trial_worker_ticket',
    IF $k.uuid_reference { $k.bound } ELSE { string::slice($k.bound, 1) }))
WHERE id != NONE;
"#;

const DEFINE_TICKET_TABLE: &str = "DEFINE TABLE IF NOT EXISTS trial_worker_ticket SCHEMALESS;";

const REFRESH_TICKETS: &str = r#"
SELECT <string> record::id(id) AS row_id, <string> record::id(id) AS key,
    type::is_uuid(record::id(id)) AS key_uuid,
    type::record('job', job_id).status AS job_status,
    legacy_youtube_refresh.params_sha256 AS plan_params_sha256,
    legacy_youtube_refresh.output_dir AS plan_output_dir,
    legacy_youtube_refresh.source_snapshot.output_dir_override AS plan_snapshot_override
FROM trial_worker_ticket WHERE dispatch_queue = 'copied_refresh' ORDER BY row_id;
"#;

/// One state per requested field: whether the record exists and the field's current value.
const READ_FIELDS: &str = r#"
RETURN $ops.map(|$op| {
    LET $key = IF $op.uuid_reference { $op.bound } ELSE { string::slice($op.bound, 1) };
    LET $rec = IF $op.surface = 'video_library' {
        (SELECT VALUE id FROM video_library WHERE <string> vv_id = $key LIMIT 1)[0]
    } ELSE { type::record($op.surface, $key) };
    LET $current = IF $op.field = 'root_path' { $rec.root_path }
        ELSE IF $op.field = 'output_dir_override' { $rec.output_dir_override }
        ELSE IF $op.field = 'params_json' { $rec.params_json }
        ELSE IF $op.field = 'copied_destination_sha256' { $rec.copied_destination_sha256 }
        ELSE IF $op.field = 'legacy_youtube_refresh.params_sha256' { $rec.legacy_youtube_refresh.params_sha256 }
        ELSE IF $op.field = 'legacy_youtube_refresh.output_dir' { $rec.legacy_youtube_refresh.output_dir }
        ELSE IF $op.field = 'legacy_youtube_refresh.source_snapshot.output_dir_override' {
            $rec.legacy_youtube_refresh.source_snapshot.output_dir_override
        } ELSE { NONE };
    RETURN { exists: $rec.id != NONE, value: $current };
});
"#;

/// Per-row compare-and-set for one page, in one transaction: every field moves from its expected
/// value to its replacement or the whole page is refused.
const WRITE_FIELDS: &str = r#"
BEGIN TRANSACTION;
FOR $op IN $ops {
    LET $key = IF $op.uuid_reference { $op.bound } ELSE { string::slice($op.bound, 1) };
    LET $expected = string::slice($op.expected, 1);
    LET $replacement = string::slice($op.replacement, 1);
    LET $rec = IF $op.surface = 'video_library' {
        (SELECT VALUE id FROM video_library WHERE <string> vv_id = $key LIMIT 1)[0]
    } ELSE { type::record($op.surface, $key) };
    LET $changed = IF $op.surface = 'video_library' AND $op.field = 'root_path' {
        UPDATE $rec SET root_path = $replacement WHERE root_path = $expected RETURN AFTER
    } ELSE IF $op.surface IN ['youtube_subscription', 'instagram_subscription']
        AND $op.field = 'output_dir_override' {
        UPDATE $rec SET output_dir_override = $replacement
            WHERE output_dir_override = $expected RETURN AFTER
    } ELSE IF $op.surface = 'job' AND $op.field = 'params_json' {
        UPDATE $rec SET params_json = $replacement WHERE params_json = $expected RETURN AFTER
    } ELSE IF $op.surface = 'trial_worker_ticket' AND $op.field = 'copied_destination_sha256' {
        UPDATE $rec SET copied_destination_sha256 = $replacement
            WHERE copied_destination_sha256 = $expected RETURN AFTER
    } ELSE IF $op.surface = 'trial_worker_ticket' AND $op.field = 'legacy_youtube_refresh.params_sha256' {
        UPDATE $rec SET legacy_youtube_refresh.params_sha256 = $replacement
            WHERE legacy_youtube_refresh.params_sha256 = $expected RETURN AFTER
    } ELSE IF $op.surface = 'trial_worker_ticket' AND $op.field = 'legacy_youtube_refresh.output_dir' {
        UPDATE $rec SET legacy_youtube_refresh.output_dir = $replacement
            WHERE legacy_youtube_refresh.output_dir = $expected RETURN AFTER
    } ELSE IF $op.surface = 'trial_worker_ticket'
        AND $op.field = 'legacy_youtube_refresh.source_snapshot.output_dir_override' {
        UPDATE $rec SET legacy_youtube_refresh.source_snapshot.output_dir_override = $replacement
            WHERE legacy_youtube_refresh.source_snapshot.output_dir_override = $expected RETURN AFTER
    } ELSE { THROW 'root rebind receipt contains an unsupported database surface' };
    IF array::len($changed) != 1 { THROW 'root rebind row changed concurrently'; };
};
COMMIT TRANSACTION;
"#;

/// Full current records, in request order; a missing record is NULL.
const EXPORT_ROWS: &str = r#"
RETURN $keys.map(|$k| {
    LET $key = IF $k.uuid_reference { $k.bound } ELSE { string::slice($k.bound, 1) };
    LET $rec = IF $k.surface = 'video_library' {
        (SELECT VALUE id FROM video_library WHERE <string> vv_id = $key LIMIT 1)[0]
    } ELSE { type::record($k.surface, $key) };
    RETURN $rec.*;
});
"#;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SurrealRootRebindStoreBackup {
    pub format: String,
    pub rows_path: String,
    pub rows_sha256: String,
    pub row_count: u64,
    pub verified: bool,
}

/// Schema-v5 receipt: the v4 receipt fields (flattened, so the SQLite-era status reader still
/// parses it) plus the SurrealDB row backup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SurrealRootRebindReceipt {
    #[serde(flatten)]
    pub receipt: RootRebindReceipt,
    pub store_backup: SurrealRootRebindStoreBackup,
}

#[derive(Deserialize)]
struct FieldState {
    exists: bool,
    value: Value,
}

#[derive(Serialize, Deserialize)]
struct StoreRowsDocument {
    format: String,
    receipt_id: String,
    from_root: String,
    to_root: String,
    rows: Vec<StoreRow>,
}

#[derive(Serialize, Deserialize)]
struct StoreRow {
    surface: String,
    row_id: String,
    record: Value,
}

type ChangeKey = (String, String, String);

/// One field move of a database page: the row holds `from` before the page and `to` after it.
#[derive(Clone)]
struct PageOp<'a> {
    change: &'a RootRebindRowChange,
    from: String,
    to: String,
}

impl PageOp<'_> {
    fn json(&self) -> Value {
        let mut op = record_binding(&self.change.surface, &self.change.row_id);
        op["field"] = json!(self.change.field);
        op["expected"] = json!(text_bound(&self.from));
        op["replacement"] = json!(text_bound(&self.to));
        op
    }

    fn reversed(&self) -> Self {
        Self { change: self.change, from: self.to.clone(), to: self.from.clone() }
    }
}

enum PageOutcome {
    Committed,
    NotCommitted(String),
    Unknown(String),
}

/// How a database phase stopped: with no recorded row changed by the call, or with its outcome
/// left for Reconcile to settle (SurrealDB could not be read back).
enum PhaseFailure {
    Unchanged(EngineError),
    Unsettled(EngineError),
}

const PAGE_SETTLE_PAUSE: std::time::Duration = std::time::Duration::from_millis(500);

const STALE_ADVICE: &str = "Pause the download queue (it also stops automatic subscription refreshes from \
    queueing new jobs), prepare a new rebind and apply it, then resume the queue";

/// The SQLite stale-snapshot check, with how to get past it in this build.
fn reject_stale_snapshot(receipt: &RootRebindReceipt, current: Vec<RootRebindRowChange>) -> Result<()> {
    root_rebind::reject_unrecorded_changes(receipt, current).map_err(|error| match error {
        EngineError::InstallFailed(message) => invalid(format!("{message}. {STALE_ADVICE}")),
        other => other,
    })
}

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::InstallFailed(message.into())
}

fn store_failed(context: &'static str) -> impl Fn(String) -> EngineError {
    move |error| invalid(format!("root rebind could not {context} in SurrealDB: {error}"))
}

fn now_ms() -> i64 {
    crate::surreal_trial_work_store::now_ms()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Free text is sent with a leading `~` so the RPC layer never reads it as a record or UUID.
fn text_bound(value: &str) -> String {
    format!("~{value}")
}

fn canonical_uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|uuid| uuid.to_string() == value)
}

/// Address of one row. Migrated video libraries are keyed by a hash, so they are found by id;
/// every other surface is keyed by its id, as a UUID when the id is a canonical UUID.
fn record_binding(surface: &str, row_id: &str) -> Value {
    let uuid_reference = surface != "video_library" && canonical_uuid(row_id);
    json!({
        "surface": surface,
        "bound": if uuid_reference { row_id.to_owned() } else { text_bound(row_id) },
        "uuid_reference": uuid_reference,
    })
}

/// Confirm that the row's record key is the address `record_binding` will use for it.
fn addressable_row_id(surface: &str, row: &Value) -> Result<String> {
    let row_id = row["row_id"]
        .as_str()
        .ok_or_else(|| invalid(format!("root rebind found a {surface} row without an id")))?;
    if surface != "video_library"
        && (row["key"].as_str() != Some(row_id)
            || row["key_uuid"].as_bool() != Some(canonical_uuid(row_id)))
    {
        return Err(invalid(format!(
            "root rebind cannot address SurrealDB {surface} record {row_id} by its id"
        )));
    }
    Ok(row_id.to_owned())
}

fn supported_store_field(surface: &str, field: &str) -> bool {
    STORE_FIELDS.contains(&(surface, field))
}

fn change_key(change: &RootRebindRowChange) -> ChangeKey {
    (change.surface.clone(), change.row_id.clone(), change.field.clone())
}

fn sort_changes(changes: &mut [RootRebindRowChange]) {
    changes.sort_by(|left, right| {
        (&left.surface, &left.row_id, &left.field).cmp(&(&right.surface, &right.row_id, &right.field))
    });
}

/// The text at a dotted field path of an exported record.
fn field_text<'a>(record: &'a Value, field: &str) -> Option<&'a str> {
    field.split('.').try_fold(record, |value, part| value.get(part))?.as_str()
}

fn statement_rows<'a>(results: &'a [Value], index: usize, what: &str) -> Result<&'a Vec<Value>> {
    results
        .get(index)
        .and_then(Value::as_array)
        .ok_or_else(|| invalid(format!("SurrealDB did not return the {what} for root rebind")))
}

fn operation_lock() -> Result<MutexGuard<'static, ()>> {
    root_rebind::ROOT_REBIND_OPERATION_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| invalid("root rebind operation lock is poisoned"))
}

fn no_observer(_: &str) -> bool {
    false
}

/// A queued copied download binds the attempt destination recorded by the SQLite runner. When
/// that record names the old root for the current attempt, its folders move with `output_dir`.
fn remap_attempt_destination(params_json: &str, from: &str, to: &str) -> Result<Option<String>> {
    let mut value: Value = serde_json::from_str(params_json)?;
    let Some(resolution) = value
        .get_mut("destination_resolution")
        .and_then(Value::as_object_mut)
    else {
        return Ok(None);
    };
    let mut changed = false;
    for key in ["requested_dir", "actual_dir"] {
        let Some(path) = resolution.get(key).and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        if let Ok(Some(remainder)) = root_rebind::descendant_remainder(&path, from) {
            resolution.insert(key.to_owned(), Value::String(root_rebind::join_root(to, &remainder)));
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    Ok(Some(serde_json::to_string(&value)?))
}

fn write_receipt(paths: &AppPaths, receipt: &SurrealRootRebindReceipt) -> Result<PathBuf> {
    let path = root_rebind::validated_receipt_path(paths, &receipt.receipt.id)?;
    let text = format!("{}\n", serde_json::to_string_pretty(receipt)?);
    persistence::atomic_write_text(&path, &text)?;
    Ok(path)
}

fn receipt_path_text(paths: &AppPaths, id: &str) -> String {
    root_rebind::validated_receipt_path(paths, id)
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|_| id.to_owned())
}

/// Read a schema-v5 receipt by id.
fn read_v5_receipt(paths: &AppPaths, id: &str) -> Result<SurrealRootRebindReceipt> {
    let path = root_rebind::validated_receipt_path(paths, id)?;
    let receipt: SurrealRootRebindReceipt = serde_json::from_slice(&std::fs::read(&path)?)?;
    if receipt.receipt.id != id {
        return Err(invalid(format!(
            "root rebind receipt content id does not match requested id: {}",
            path.to_string_lossy()
        )));
    }
    Ok(receipt)
}

/// The refusal for a receipt written by the retired SQLite build.
fn sqlite_era_refusal(paths: &AppPaths, receipt: &RootRebindReceipt, operation: &str) -> EngineError {
    invalid(sqlite_era_message(paths, receipt, operation))
}

/// Why a receipt written by the retired SQLite build is refused or skipped: it names the receipt,
/// states what this build can see of its state, and what the operator can do; nothing is changed.
fn sqlite_era_message(paths: &AppPaths, receipt: &RootRebindReceipt, operation: &str) -> String {
    let receipt_path = receipt_path_text(paths, &receipt.id);
    let receipts_dir = paths.root_rebind_receipts_dir().to_string_lossy().to_string();
    let backup_dir = paths
        .root_rebind_backups_dir()
        .join(&receipt.id)
        .to_string_lossy()
        .to_string();
    let aliases_path = paths.root_aliases_config_path().to_string_lossy().to_string();
    let feature_path = paths
        .feature_storage_roots_config_path()
        .to_string_lossy()
        .to_string();
    let lead = if operation == "recovery" {
        format!("root rebind recovery skipped receipt {receipt_path}")
    } else {
        format!("root rebind {operation} refused for receipt {receipt_path}")
    };
    let mut message = format!(
        "{lead}: it was written by the retired SQLite build \
         (schema v{}, status {}, phase {}). This SurrealDB build does not apply, roll back or resume SQLite-era \
         receipts, because their backup is a SQLite file and their row checks ran against SQLite. Nothing was changed.",
        receipt.schema_version, receipt.status, receipt.phase
    );
    // Recovery refuses only receipts it could not observe as complete with their exact alias.
    let incomplete = matches!(receipt.status.as_str(), "applying" | "rolling_back") || operation == "recovery";
    if !incomplete && (receipt.status == "prepared" || receipt.status == "rolled_back") {
        message.push_str(&format!(
            " Prepare a new rebind from {} to {} in this build instead.",
            receipt.from_root, receipt.to_root
        ));
        return message;
    }
    let alias_state = sqlite_era_alias_state(paths, receipt);
    let feature_change = receipt
        .affected_rows
        .iter()
        .find(|change| change.surface == FEATURE_SURFACE && change.field == "video_root");
    let feature_now = config::load_feature_storage_roots_config(paths)
        .ok()
        .map(|feature| feature.video_root.unwrap_or_else(|| "unset".to_owned()))
        .unwrap_or_else(|| "unreadable".to_owned());
    if incomplete {
        message.push_str(" It is incomplete.");
    }
    message.push_str(&format!(
        " The database rows it records under affected_rows were carried into SurrealDB by the migration as \
         SQLite last held them. Current state: alias {} in {aliases_path} is {alias_state}; feature video_root \
         in {feature_path} is {feature_now}",
        receipt.id
    ));
    match feature_change {
        Some(change) => message.push_str(&format!(
            " (prepared change {} -> {}).",
            change.original_value, change.rebound_value
        )),
        None => message.push_str(" (no prepared feature-root change)."),
    }
    if operation == "rollback" && !incomplete {
        message.push_str(&format!(
            " To undo it, set the changed folders back by hand from the original values under affected_rows, \
             remove alias {} from {aliases_path} and set video_root back if it changed; copies of both configs \
             as they were before the rebind are in {backup_dir}.",
            receipt.id
        ));
    } else {
        message.push_str(&format!(
            " If the alias is active and the stored folders already point at {to}, the move is complete: move this \
             receipt file out of {receipts_dir}. Otherwise remove alias {id} from {aliases_path} if present, set \
             video_root back to the prepared original if it changed (pre-rebind copies are in {backup_dir}), move \
             this receipt file out of {receipts_dir}, and prepare a new rebind from {from} to {to} in this build.",
            to = receipt.to_root,
            id = receipt.id,
            from = receipt.from_root,
        ));
    }
    message
}

/// The receipt's alias as this build finds it, compared with the alias apply publishes for it.
fn sqlite_era_alias_state(paths: &AppPaths, receipt: &RootRebindReceipt) -> String {
    let aliases = match root_rebind::load_root_aliases(paths) {
        Ok(aliases) => aliases,
        Err(error) => return format!("unreadable ({error})"),
    };
    let expected_receipt_path = paths
        .root_rebind_receipts_dir()
        .join(format!("{}.json", receipt.id))
        .to_string_lossy()
        .to_string();
    let matching = aliases.aliases.iter().filter(|alias| alias.id == receipt.id).collect::<Vec<_>>();
    let Some(alias) = matching.first() else { return "not present".to_owned() };
    let mut differences = Vec::new();
    if matching.len() > 1 {
        differences.push("listed more than once".to_owned());
    }
    if alias.status != "active" {
        differences.push(format!("status {}", alias.status));
    }
    if alias.from_root != receipt.from_root || alias.to_root != receipt.to_root {
        differences.push("its roots differ from the receipt".to_owned());
    }
    if alias.verified_at_ms != receipt.target_verified_at_ms {
        differences.push("its verification time differs from the receipt".to_owned());
    }
    if !same_path(&alias.receipt_path, &expected_receipt_path) {
        differences.push(format!("its receipt_path is {}", alias.receipt_path));
    }
    if aliases.schema_version != root_rebind::ROOT_ALIAS_SCHEMA_VERSION {
        differences.push(format!("the alias file has schema {}", aliases.schema_version));
    }
    if differences.is_empty() {
        "active and exactly as apply publishes it".to_owned()
    } else {
        format!("present but not as apply publishes it ({})", differences.join("; "))
    }
}

/// One recovery outcome for a SQLite-era receipt: the receipt itself when it is complete with its
/// exact alias, otherwise a skipped entry with the reason. It never stops the recovery loop.
fn sqlite_era_recovery_outcome(paths: &AppPaths, receipt: &RootRebindReceipt) -> Value {
    let skipped = |current: &RootRebindReceipt, reason: String| {
        json!({
            "id": current.id, "schema_version": current.schema_version, "status": current.status,
            "phase": current.phase, "from_root": current.from_root, "to_root": current.to_root,
            "recovery": "skipped", "recovery_reason": reason,
        })
    };
    match completed_sqlite_era_receipt(paths, receipt) {
        Ok(Some(completed)) => serde_json::to_value(&completed)
            .unwrap_or_else(|error| skipped(&completed, format!("the receipt could not be reported: {error}"))),
        Ok(None) => {
            let current = root_rebind::root_rebind_receipt_status(paths, &receipt.id).unwrap_or_else(|_| receipt.clone());
            skipped(&current, sqlite_era_message(paths, &current, "recovery"))
        }
        Err(error) => skipped(
            receipt,
            format!(
                "root rebind recovery skipped receipt {}: it could not be checked ({error}). Nothing was changed.",
                receipt_path_text(paths, &receipt.id)
            ),
        ),
    }
}

/// Load a schema-v5 receipt for `operation`, refusing SQLite-era and unknown schemas.
fn load_v5_receipt(paths: &AppPaths, id: &str, operation: &str) -> Result<SurrealRootRebindReceipt> {
    let header = root_rebind::root_rebind_receipt_status(paths, id)?;
    if header.schema_version == root_rebind::ROOT_REBIND_RECEIPT_SCHEMA_VERSION {
        return Err(sqlite_era_refusal(paths, &header, operation));
    }
    if header.schema_version != SURREAL_ROOT_REBIND_RECEIPT_SCHEMA_VERSION {
        return Err(invalid(if operation == "rollback" {
            "root rebind receipt schema is stale; automatic rollback is unsafe"
        } else {
            "root rebind receipt schema is stale; prepare a new dry run before applying"
        }));
    }
    read_v5_receipt(paths, id)
}

impl SurrealTrial {
    fn root_rebind_writes(&self) -> Result<MutexGuard<'_, ()>> {
        self.writes
            .lock()
            .map_err(|_| invalid("SurrealDB writer lock is poisoned"))
    }

    /// The SQLite `affected_running_destination_job_ids`, read from the store.
    fn root_rebind_running_job_ids(&self, from: &str, to: Option<&str>) -> Result<Vec<String>> {
        let results = self
            .query(RUNNING_JOBS, json!({}))
            .map_err(store_failed("read running jobs"))?;
        let mut affected = Vec::new();
        for row in statement_rows(&results, 0, "running jobs")? {
            let job_id = row["job_id"]
                .as_str()
                .ok_or_else(|| invalid("root rebind found a running job without an id"))?;
            let (Some(job_type), Some(params_json)) = (row["type"].as_str(), row["params_json"].as_str())
            else {
                return Err(invalid(format!(
                    "root rebind cannot prove the destination of running job {job_id}"
                )));
            };
            if root_rebind::running_job_affects_rebind(job_id, job_type, params_json, from, to)? {
                root_rebind::record_affected_running_job(&mut affected, job_id.to_owned())?;
            }
        }
        Ok(affected)
    }

    fn root_rebind_refuse_running(&self, from: &str, to: &str, operation: &str) -> Result<()> {
        root_rebind::refuse_if_running_jobs_affected(
            self.root_rebind_running_job_ids(from, Some(to))?,
            operation,
        )
        .map(|_| ())
    }

    /// Every stored library media path (NULL/NONE as `None`), in record order.
    fn root_rebind_library_media_paths(&self) -> Result<Vec<Option<String>>> {
        let mut paths = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let results = self
                .query(LIBRARY_PATHS, json!({"cursor": cursor, "limit": LIBRARY_PAGE}))
                .map_err(store_failed("read library media paths"))?;
            let page = statement_rows(&results, 0, "library media paths")?;
            for row in page {
                match row.get("media_path") {
                    None | Some(Value::Null) => paths.push(None),
                    Some(Value::String(path)) => paths.push(Some(path.clone())),
                    Some(_) => return Err(invalid("root rebind found a non-text library media path")),
                }
            }
            if page.len() < LIBRARY_PAGE {
                return Ok(paths);
            }
            cursor = page.last().map(|row| row["cursor"].clone()).unwrap_or(Value::Null);
            if cursor.is_null() {
                return Ok(paths);
            }
        }
    }

    /// `(row_id, value)` of the three path columns the SQLite rebind scans.
    fn root_rebind_path_rows(&self) -> Result<Vec<(&'static str, &'static str, Vec<(String, String)>)>> {
        let results = self
            .query(PATH_COLUMNS, json!({}))
            .map_err(store_failed("read stored folders"))?;
        let mut surfaces = Vec::new();
        for (index, (surface, field)) in [
            ("video_library", "root_path"),
            ("youtube_subscription", "output_dir_override"),
            ("instagram_subscription", "output_dir_override"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut values = Vec::new();
            for row in statement_rows(&results, index, surface)? {
                let row_id = addressable_row_id(surface, row)?;
                let value = row["value"].as_str().ok_or_else(|| {
                    invalid(format!("root rebind found a non-text {surface}.{field} for {row_id}"))
                })?;
                values.push((row_id, value.to_owned()));
            }
            surfaces.push((surface, field, values));
        }
        Ok(surfaces)
    }

    /// `(row_id, params_json)` of every queued job.
    fn root_rebind_queued_jobs(&self) -> Result<Vec<(String, String)>> {
        let mut jobs = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let results = self
                .query(QUEUED_JOBS, json!({"cursor": cursor, "limit": JOB_PAGE}))
                .map_err(store_failed("read queued jobs"))?;
            let page = statement_rows(&results, 0, "queued jobs")?;
            for row in page {
                let row_id = addressable_row_id("job", row)?;
                let params = row["params_json"].as_str().ok_or_else(|| {
                    invalid(format!("root rebind found queued job {row_id} without parameters"))
                })?;
                jobs.push((row_id, params.to_owned()));
            }
            if page.len() < JOB_PAGE {
                return Ok(jobs);
            }
            cursor = page.last().map(|row| row["cursor"].clone()).unwrap_or(Value::Null);
            if cursor.is_null() {
                return Ok(jobs);
            }
        }
    }

    /// The SQLite `collect_database_rebind_changes`, read from the store, plus the worker-ticket
    /// projections of the rebound queued jobs.
    fn root_rebind_collect(&self, from: &str, to: &str) -> Result<Vec<RootRebindRowChange>> {
        let mut changes = Vec::new();
        for (surface, field, rows) in self.root_rebind_path_rows()? {
            for (row_id, value) in rows {
                changes.extend(root_rebind::path_rebind_change(surface, row_id, field, value, from, to)?);
            }
        }
        let mut jobs = BTreeMap::new();
        for (row_id, params) in self.root_rebind_queued_jobs()? {
            if let Some(change) = root_rebind::queued_destination_change(row_id.clone(), params, from, to)? {
                jobs.insert(row_id, change);
            }
        }

        // A copied download is claimable only while its ticket digest is the binding of its
        // current parameters; rebind the digest with the parameters.
        let mut ticket_changes = Vec::new();
        let mut blocked = Vec::new();
        let ids = jobs.keys().cloned().collect::<Vec<_>>();
        for chunk in ids.chunks(FIELD_PAGE) {
            let keys = chunk.iter().map(|id| record_binding(TICKET, id)).collect::<Vec<_>>();
            let results = self
                .query(TICKETS_BY_KEY, json!({"keys": keys}))
                .map_err(store_failed("read worker tickets"))?;
            for ticket in statement_rows(&results, 0, "worker tickets")? {
                let (Some(key), Some(digest)) = (
                    ticket["key"].as_str(),
                    ticket["copied_destination_sha256"].as_str(),
                ) else {
                    continue;
                };
                let Some(change) = jobs.get_mut(key) else { continue };
                let Some(attempt) = ticket["attempt_no"].as_u64().and_then(|value| u32::try_from(value).ok())
                else {
                    continue;
                };
                if copied_destination_binding(&change.original_value, attempt)
                    .ok()
                    .flatten()
                    .as_deref()
                    != Some(digest)
                {
                    continue;
                }
                let mut rebound = change.rebound_value.clone();
                let mut binding = copied_destination_binding(&rebound, attempt).ok().flatten();
                if binding.is_none() {
                    if let Some(remapped) = remap_attempt_destination(&rebound, from, to)? {
                        binding = copied_destination_binding(&remapped, attempt).ok().flatten();
                        rebound = remapped;
                    }
                }
                match binding {
                    Some(next) => {
                        change.rebound_value = rebound;
                        ticket_changes.push(RootRebindRowChange {
                            surface: TICKET.to_owned(),
                            row_id: key.to_owned(),
                            field: TICKET_DIGEST.to_owned(),
                            original_value: digest.to_owned(),
                            rebound_value: next,
                        });
                    }
                    None => blocked.push(key.to_owned()),
                }
            }
        }
        if !blocked.is_empty() {
            let listed = blocked.iter().take(MAX_LISTED_JOBS).cloned().collect::<Vec<_>>().join(",");
            return Err(invalid(format!(
                "root rebind cannot keep {} queued download(s) claimable after the move, because their saved \
                 destination binding would no longer match: {listed}. Cancel and retry these downloads, then prepare again",
                blocked.len()
            )));
        }

        // A copied YouTube refresh plan is claimed only while it matches its job's parameter hash
        // and its subscription's folder; its saved destination moves with them.
        // The ticket table first exists when a job is queued; a profile that never queued one
        // has no such table and SurrealDB refuses to select from it (WP-0354).
        self.query(DEFINE_TICKET_TABLE, json!({}))
            .map_err(store_failed("prepare the refresh plan read"))?;
        let results = self
            .query(REFRESH_TICKETS, json!({}))
            .map_err(store_failed("read refresh plans"))?;
        for plan in statement_rows(&results, 0, "refresh plans")? {
            if plan["job_status"].as_str() != Some("queued") {
                continue;
            }
            let row_id = addressable_row_id(TICKET, plan)?;
            if let (Some(job), Some(current)) = (jobs.get(&row_id), plan["plan_params_sha256"].as_str()) {
                if current == sha256_hex(job.original_value.as_bytes()) {
                    ticket_changes.push(RootRebindRowChange {
                        surface: TICKET.to_owned(),
                        row_id: row_id.clone(),
                        field: PLAN_PARAMS.to_owned(),
                        original_value: current.to_owned(),
                        rebound_value: sha256_hex(job.rebound_value.as_bytes()),
                    });
                }
            }
            for (column, field) in [("plan_output_dir", PLAN_OUTPUT), ("plan_snapshot_override", PLAN_SNAPSHOT)] {
                if let Some(path) = plan[column].as_str() {
                    ticket_changes.extend(root_rebind::path_rebind_change(
                        TICKET,
                        row_id.clone(),
                        field,
                        path.to_owned(),
                        from,
                        to,
                    )?);
                }
            }
        }
        changes.extend(jobs.into_values());
        changes.extend(ticket_changes);
        sort_changes(&mut changes);
        Ok(changes)
    }

    fn root_rebind_read_fields(&self, changes: &[&RootRebindRowChange]) -> Result<Vec<FieldState>> {
        let mut states = Vec::with_capacity(changes.len());
        for chunk in changes.chunks(FIELD_PAGE) {
            let ops = chunk
                .iter()
                .map(|change| {
                    let mut op = record_binding(&change.surface, &change.row_id);
                    op["field"] = json!(change.field);
                    op
                })
                .collect::<Vec<_>>();
            let results = self
                .query(READ_FIELDS, json!({"ops": ops}))
                .map_err(store_failed("read recorded rows"))?;
            let page: Vec<FieldState> =
                serde_json::from_value(results.into_iter().next().unwrap_or(Value::Null))?;
            if page.len() != chunk.len() {
                return Err(invalid("SurrealDB did not return one state per recorded row"));
            }
            states.extend(page);
        }
        Ok(states)
    }

    /// Move every recorded store field from its expected to its replacement value with per-row
    /// compare-and-set, the SQLite `apply_recorded_database_changes` rules, then read every field
    /// back. Callers hold the store writer lock for the whole call.
    ///
    /// The server takes at most 4 MiB per request, so the rows go in pages of one transaction
    /// each; a job and its worker ticket always share a page. Every row is checked before the
    /// first page. A failed or unanswered page is settled by reading its rows back and retried
    /// once; a page that still cannot be written makes the pages already written go back to
    /// their previous values before the lock is released, so the call leaves the recorded rows
    /// either all moved or all unchanged. Only when SurrealDB cannot be read back at all is the
    /// outcome left unsettled, for Reconcile to settle from the stored values.
    /// `restore` supplies rollback values read from the verified row backup.
    fn root_rebind_write_changes(
        &self,
        changes: &[RootRebindRowChange],
        forward: bool,
        restore: Option<&HashMap<ChangeKey, String>>,
        observe: &dyn Fn(&str) -> bool,
    ) -> std::result::Result<(), PhaseFailure> {
        let mut ops = Vec::new();
        for change in changes.iter().filter(|change| change.surface != FEATURE_SURFACE) {
            if !supported_store_field(&change.surface, &change.field) {
                return Err(PhaseFailure::Unchanged(invalid(
                    "root rebind receipt contains an unsupported database surface",
                )));
            }
            let (from, to) = if forward {
                (change.original_value.clone(), change.rebound_value.clone())
            } else {
                let restored = match restore {
                    Some(values) => values.get(&change_key(change)).cloned().ok_or_else(|| {
                        PhaseFailure::Unchanged(invalid(format!(
                            "root rebind row backup has no value for {}:{}",
                            change.surface, change.row_id
                        )))
                    })?,
                    None => change.original_value.clone(),
                };
                (change.rebound_value.clone(), restored)
            };
            ops.push(PageOp { change, from, to });
        }
        let recorded = ops.iter().map(|op| op.change).collect::<Vec<_>>();
        let states = self.root_rebind_read_fields(&recorded).map_err(PhaseFailure::Unchanged)?;
        let mut groups: BTreeMap<(String, String), Vec<PageOp>> = BTreeMap::new();
        for (op, state) in ops.iter().zip(&states) {
            let change = op.change;
            if !state.exists {
                // A finished or removed job's ticket no longer guards a claim.
                if change.surface == TICKET {
                    continue;
                }
                return Err(PhaseFailure::Unchanged(invalid(format!(
                    "root rebind receipt row is missing: {}:{}",
                    change.surface, change.row_id
                ))));
            }
            match state.value.as_str() {
                Some(value) if value == op.to => continue,
                Some(value) if value == op.from => {}
                _ => {
                    return Err(PhaseFailure::Unchanged(invalid(format!(
                        "root rebind refused to overwrite a changed row: {}:{}",
                        change.surface, change.row_id
                    ))))
                }
            }
            let group = if change.surface == "job" || change.surface == TICKET {
                ("job".to_owned(), change.row_id.clone())
            } else {
                (change.surface.clone(), change.row_id.clone())
            };
            groups.entry(group).or_default().push(op.clone());
        }
        let mut pages: Vec<Vec<PageOp>> = Vec::new();
        let mut page: Vec<PageOp> = Vec::new();
        let mut page_bytes = 0;
        for group in groups.into_values() {
            let bytes = group.iter().map(|op| op.json().to_string().len() + 1).sum::<usize>();
            if !page.is_empty()
                && (page.len() + group.len() > WRITE_PAGE_OPS || page_bytes + bytes > WRITE_BUDGET_BYTES)
            {
                pages.push(std::mem::take(&mut page));
                page_bytes = 0;
            }
            page.extend(group);
            page_bytes += bytes;
        }
        if !page.is_empty() {
            pages.push(page);
        }
        let label = if forward { "apply" } else { "rollback" };
        let total = pages.len();
        for (index, page) in pages.iter().enumerate() {
            match self.root_rebind_commit_page(page, label, observe) {
                PageOutcome::Committed => {}
                PageOutcome::Unknown(reason) => {
                    return Err(PhaseFailure::Unsettled(invalid(format!(
                        "root rebind {label} could not confirm whether database page {} of {total} was written \
                         ({reason}). The {index} page(s) before it are written. The receipt stays in progress; \
                         Reconcile interrupted operation settles every recorded row from its stored value before \
                         it continues",
                        index + 1
                    ))))
                }
                PageOutcome::NotCommitted(reason) => {
                    return Err(self.root_rebind_undo_pages(&pages[..index], page, label, index + 1, total, &reason, observe))
                }
            }
        }
        let states = self.root_rebind_read_fields(&recorded).map_err(|error| {
            PhaseFailure::Unsettled(invalid(format!(
                "root rebind {label} wrote all {total} database page(s) but could not read them back ({error}); \
                 Reconcile interrupted operation verifies them before it continues"
            )))
        })?;
        for (op, state) in ops.iter().zip(&states) {
            if !state.exists && op.change.surface == TICKET {
                continue;
            }
            if state.value.as_str() != Some(op.to.as_str()) {
                return Err(PhaseFailure::Unsettled(invalid(format!(
                    "root rebind state verification failed for {}:{}",
                    op.change.surface, op.change.row_id
                ))));
            }
        }
        Ok(())
    }

    /// Commit one page. A failed or unanswered request is settled by reading the page's rows
    /// back (a page is one transaction, so it is visible entirely or not at all) and, when it
    /// did not land, retried once; compare-and-set keeps a late first attempt and the retry from
    /// both applying. `observe` may inject a lost request or a lost response, for proofs.
    fn root_rebind_commit_page(&self, page: &[PageOp], label: &str, observe: &dyn Fn(&str) -> bool) -> PageOutcome {
        let ops = page.iter().map(PageOp::json).collect::<Vec<_>>();
        let send = || self.query(WRITE_FIELDS, json!({"ops": ops}));
        let first = if observe(&format!("{label}:database_page_send")) {
            Err("the request did not reach SurrealDB (injected fault)".to_owned())
        } else {
            send()
        };
        let error = match first {
            Ok(_) if !observe(&format!("{label}:database_page")) => return PageOutcome::Committed,
            Ok(_) => "the SurrealDB answer was lost after the request was sent (injected fault)".to_owned(),
            Err(error) => error,
        };
        match self.root_rebind_settle_page(page) {
            PageOutcome::NotCommitted(_) => {}
            PageOutcome::Committed => return PageOutcome::Committed,
            PageOutcome::Unknown(reason) => return PageOutcome::Unknown(format!("{error}; {reason}")),
        }
        if observe(&format!("{label}:database_page_retry")) {
            return PageOutcome::NotCommitted(format!("{error}; the retry was refused (injected fault)"));
        }
        match send() {
            Ok(_) => {
                observe(&format!("{label}:database_page"));
                PageOutcome::Committed
            }
            Err(retry) => match self.root_rebind_settle_page(page) {
                PageOutcome::Committed => PageOutcome::Committed,
                PageOutcome::NotCommitted(_) => PageOutcome::NotCommitted(format!("{error}; retry: {retry}")),
                PageOutcome::Unknown(reason) => PageOutcome::Unknown(format!("{error}; retry: {retry}; {reason}")),
            },
        }
    }

    /// Whether a page landed, from its rows' current values.
    fn root_rebind_settle_page(&self, page: &[PageOp]) -> PageOutcome {
        // Let an answer that was lost in transit finish on the server before reading back.
        std::thread::sleep(PAGE_SETTLE_PAUSE);
        let changes = page.iter().map(|op| op.change).collect::<Vec<_>>();
        let states = match self.root_rebind_read_fields(&changes) {
            Ok(states) => states,
            Err(error) => return PageOutcome::Unknown(format!("its rows could not be read back: {error}")),
        };
        let (mut landed, mut waiting) = (0, 0);
        for (op, state) in page.iter().zip(&states) {
            if !state.exists && op.change.surface == TICKET {
                continue;
            }
            if state.value.as_str() == Some(op.to.as_str()) {
                landed += 1;
            } else {
                waiting += 1;
            }
        }
        match (landed, waiting) {
            (_, 0) => PageOutcome::Committed,
            (0, _) => PageOutcome::NotCommitted(String::new()),
            _ => PageOutcome::Unknown("only part of the page is visible".to_owned()),
        }
    }

    /// Set the pages already written by this call back to their previous values, newest first,
    /// and prove every one of their rows holds its previous value again and the failed page is
    /// still absent. A page that SurrealDB keeps processing longer than the client timeout plus
    /// the settle pause can still land after this check; Reconcile and a later apply or rollback
    /// settle such rows from their stored values (compare-and-set skips rows already moved).
    fn root_rebind_undo_pages(
        &self,
        written: &[Vec<PageOp>],
        failed: &[PageOp],
        label: &str,
        failed_page: usize,
        total: usize,
        reason: &str,
        observe: &dyn Fn(&str) -> bool,
    ) -> PhaseFailure {
        let undo_label = format!("{label}_undo");
        let partial = |detail: String| {
            PhaseFailure::Unsettled(invalid(format!(
                "root rebind {label} could not write database page {failed_page} of {total} ({reason}), and setting \
                 the pages before it back did not complete ({detail}). Some recorded rows are written; the receipt \
                 stays in progress and Reconcile interrupted operation settles every recorded row before it continues"
            )))
        };
        for page in written.iter().rev() {
            let reverse = page.iter().map(PageOp::reversed).collect::<Vec<_>>();
            match self.root_rebind_commit_page(&reverse, &undo_label, observe) {
                PageOutcome::Committed => {}
                PageOutcome::NotCommitted(detail) | PageOutcome::Unknown(detail) => return partial(detail),
            }
        }
        let undone = written.iter().flatten().collect::<Vec<_>>();
        let changes = undone.iter().map(|op| op.change).collect::<Vec<_>>();
        let states = match self.root_rebind_read_fields(&changes) {
            Ok(states) => states,
            Err(error) => return partial(format!("the rows could not be read back: {error}")),
        };
        for (op, state) in undone.iter().zip(&states) {
            if (state.exists || op.change.surface != TICKET) && state.value.as_str() != Some(op.from.as_str()) {
                return partial(format!("{}:{} did not return to its previous value", op.change.surface, op.change.row_id));
            }
        }
        // The failed page must still be absent: a first attempt that SurrealDB finished after the
        // client gave up would otherwise land beside the undone pages.
        if !matches!(self.root_rebind_settle_page(failed), PageOutcome::NotCommitted(_)) {
            return partial(format!("database page {failed_page} became visible after it was given up"));
        }
        PhaseFailure::Unchanged(invalid(format!(
            "root rebind {label} could not write database page {failed_page} of {total} ({reason}). The {} page(s) it \
             had written were set back to their previous values, so no recorded row changed",
            written.len()
        )))
    }

    /// Export exactly the records the rebind changes, write them under the receipt's backup folder,
    /// reopen and hash the file, and prove that every recorded original is in it.
    fn root_rebind_write_store_backup(
        &self,
        backup_dir: &Path,
        receipt_id: &str,
        from: &str,
        to: &str,
        changes: &[RootRebindRowChange],
    ) -> Result<SurrealRootRebindStoreBackup> {
        let refs = changes
            .iter()
            .filter(|change| change.surface != FEATURE_SURFACE)
            .map(|change| (change.surface.clone(), change.row_id.clone()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut rows = Vec::with_capacity(refs.len());
        for chunk in refs.chunks(EXPORT_PAGE) {
            let keys = chunk
                .iter()
                .map(|(surface, row_id)| record_binding(surface, row_id))
                .collect::<Vec<_>>();
            let results = self
                .query(EXPORT_ROWS, json!({"keys": keys}))
                .map_err(store_failed("export the rows it will change"))?;
            let records = statement_rows(&results, 0, "row backup")?;
            if records.len() != chunk.len() {
                return Err(invalid("SurrealDB did not return one record per backed-up row"));
            }
            for ((surface, row_id), record) in chunk.iter().zip(records) {
                if !record.is_object() {
                    return Err(invalid(format!(
                        "root rebind row disappeared while its backup was written: {surface}:{row_id}; prepare again"
                    )));
                }
                rows.push(StoreRow {
                    surface: surface.clone(),
                    row_id: row_id.clone(),
                    record: record.clone(),
                });
            }
        }
        let document = StoreRowsDocument {
            format: STORE_ROWS_FORMAT.to_owned(),
            receipt_id: receipt_id.to_owned(),
            from_root: from.to_owned(),
            to_root: to.to_owned(),
            rows,
        };
        verify_store_rows_cover(&document, changes)?;
        let text = format!("{}\n", serde_json::to_string(&document)?);
        let path = backup_dir.join(STORE_ROWS_FILE);
        persistence::atomic_write_text(&path, &text)?;
        let reopened = std::fs::read(&path)?;
        let sha256 = sha256_hex(&reopened);
        if sha256 != sha256_hex(text.as_bytes()) {
            return Err(invalid("root rebind SurrealDB row backup hash verification failed"));
        }
        let reparsed: StoreRowsDocument = serde_json::from_slice(&reopened)?;
        verify_store_rows_cover(&reparsed, changes)?;
        Ok(SurrealRootRebindStoreBackup {
            format: STORE_ROWS_FORMAT.to_owned(),
            rows_path: path.to_string_lossy().to_string(),
            rows_sha256: sha256,
            row_count: reparsed.rows.len() as u64,
            verified: true,
        })
    }

    /// The SQLite `root_rebind_dry_run`, read from the store.
    pub fn desktop_root_rebind_dry_run(&self, paths: &AppPaths, from_root: &str) -> Result<RootRebindDryRun> {
        root_rebind::canonical_root_components(from_root)?;
        let feature_root_matches = root_rebind::feature_root_matches(paths, from_root)?;
        let running_destination_job_ids = self.root_rebind_running_job_ids(from_root, None)?;
        let mut counts = [0_u64; 3];
        for (count, (_, _, rows)) in counts.iter_mut().zip(self.root_rebind_path_rows()?) {
            for (_, value) in rows {
                if root_rebind::descendant_remainder(&value, from_root)?.is_some() {
                    *count += 1;
                }
            }
        }
        let mut queued_destination_matches = 0;
        for (_, params) in self.root_rebind_queued_jobs()? {
            let mut value: Value = serde_json::from_str(&params)?;
            if root_rebind::map_queued_destination_fields(&mut value, from_root, from_root)? {
                queued_destination_matches += 1;
            }
        }
        let mut historical_library_path_matches = 0;
        for path in self.root_rebind_library_media_paths()?.into_iter().flatten() {
            if root_rebind::descendant_remainder(&path, from_root)?.is_some() {
                historical_library_path_matches += 1;
            }
        }
        Ok(RootRebindDryRun {
            feature_root_matches,
            video_library_root_matches: counts[0],
            youtube_subscription_override_matches: counts[1],
            instagram_subscription_override_matches: counts[2],
            queued_destination_matches,
            running_destination_matches: running_destination_job_ids.len() as u64,
            running_destination_job_ids,
            historical_library_path_matches,
        })
    }

    /// The SQLite `prepare_root_rebind_cancellable` against the store: identity proof on both
    /// roots, the recorded changes, and the verified store-row and config backups.
    pub fn desktop_root_rebind_prepare(
        &self,
        paths: &AppPaths,
        from_root: &str,
        to_root: &Path,
        evidence: &[RootIdentityEvidence],
        cancellation: &AtomicBool,
    ) -> Result<SurrealRootRebindReceipt> {
        self.desktop_root_rebind_prepare_observed(paths, from_root, to_root, evidence, cancellation, &no_observer)
    }

    /// `desktop_root_rebind_prepare` with a hook called at each durable step boundary.
    pub fn desktop_root_rebind_prepare_observed(
        &self,
        paths: &AppPaths,
        from_root: &str,
        to_root: &Path,
        evidence: &[RootIdentityEvidence],
        cancellation: &AtomicBool,
        observe: &dyn Fn(&str) -> bool,
    ) -> Result<SurrealRootRebindReceipt> {
        root_rebind::canonical_root_components(from_root)?;
        let to_root_text = to_root.to_string_lossy().to_string();
        root_rebind::canonical_root_components(&to_root_text)?;
        self.root_rebind_refuse_running(from_root, &to_root_text, "prepare")?;
        root_rebind::validate_proposed_root_alias(paths, from_root, to_root)?;
        root_rebind::probe_rebind_roots(from_root, to_root, cancellation)?;
        if evidence.len() > root_rebind::MAX_IDENTITY_EVIDENCE {
            return Err(invalid(format!(
                "root identity evidence must contain at most {} canonical entries",
                root_rebind::MAX_IDENTITY_EVIDENCE
            )));
        }
        let old_root = Path::new(from_root);
        let canonical_old_root = root_rebind::canonical_identity_old_root(old_root, cancellation)?;
        // The SQLite selection reads `ORDER BY lower(media_path),media_path` over non-NULL paths
        // whose space-trimmed text is not empty; SQLite `lower` and `trim` are ASCII-only.
        let mut stored = self
            .root_rebind_library_media_paths()?
            .into_iter()
            .flatten()
            .filter(|path| !path.trim_matches(' ').is_empty())
            .collect::<Vec<_>>();
        stored.sort_by(|left, right| {
            left.to_ascii_lowercase()
                .cmp(&right.to_ascii_lowercase())
                .then_with(|| left.cmp(right))
        });
        let (selected, _candidate_probe_count) = root_rebind::select_identity_evidence_candidates(
            old_root,
            &canonical_old_root,
            stored.into_iter().map(Ok),
            cancellation,
        )?;
        let verified_evidence =
            root_rebind::trusted_identity_evidence_from_selection(to_root, evidence, selected, cancellation)?;
        let id = format!("root-rebind-{}", Uuid::new_v4());
        let mut affected_rows = self.root_rebind_collect(from_root, &to_root_text)?;
        affected_rows.extend(root_rebind::feature_root_rebind_change(paths, from_root, &to_root_text)?);
        sort_changes(&mut affected_rows);
        let backup_dir = paths.root_rebind_backups_dir().join(&id);
        std::fs::create_dir_all(&backup_dir)?;
        let store_backup =
            self.root_rebind_write_store_backup(&backup_dir, &id, from_root, &to_root_text, &affected_rows)?;
        let backup = root_rebind::finish_verified_backup(
            paths,
            &backup_dir,
            String::new(),
            SQLITE_NOT_USED.to_owned(),
            String::new(),
        )?;
        let dry_run = self.desktop_root_rebind_dry_run(paths, from_root)?;
        observe("prepare:backups_written");
        let now = now_ms();
        let receipt = SurrealRootRebindReceipt {
            receipt: RootRebindReceipt {
                schema_version: SURREAL_ROOT_REBIND_RECEIPT_SCHEMA_VERSION,
                id,
                from_root: from_root.to_string(),
                to_root: to_root_text,
                target_verified_at_ms: now,
                status: "prepared".to_string(),
                phase: "backups_verified".to_string(),
                identity_evidence: verified_evidence,
                dry_run,
                backup,
                affected_rows,
                created_at_ms: now,
                updated_at_ms: now,
            },
            store_backup,
        };
        if let Err(error) = write_receipt(paths, &receipt) {
            let backup_dir = paths.root_rebind_backups_dir().join(&receipt.receipt.id);
            return match std::fs::remove_dir_all(&backup_dir) {
                Ok(()) => Err(error),
                Err(cleanup_error) => Err(invalid(format!(
                    "root rebind receipt persistence failed ({error}); orphan backup cleanup also failed at {} ({cleanup_error})",
                    backup_dir.to_string_lossy()
                ))),
            };
        }
        Ok(receipt)
    }

    /// The SQLite `apply_prepared_root_rebind_cancellable` against the store.
    pub fn desktop_root_rebind_apply(
        &self,
        paths: &AppPaths,
        receipt_id: &str,
        cancellation: &AtomicBool,
    ) -> Result<SurrealRootRebindReceipt> {
        self.desktop_root_rebind_apply_observed(paths, receipt_id, cancellation, &no_observer)
    }

    /// `desktop_root_rebind_apply` with a hook called at each durable step boundary.
    pub fn desktop_root_rebind_apply_observed(
        &self,
        paths: &AppPaths,
        receipt_id: &str,
        cancellation: &AtomicBool,
        observe: &dyn Fn(&str) -> bool,
    ) -> Result<SurrealRootRebindReceipt> {
        let _operation_guard = operation_lock()?;
        let mut receipt = load_v5_receipt(paths, receipt_id, "apply")?;
        if !matches!(receipt.receipt.status.as_str(), "prepared" | "applying" | "applied") {
            return Err(invalid("root rebind receipt is not applicable"));
        }
        let (from, to) = (receipt.receipt.from_root.clone(), receipt.receipt.to_root.clone());
        self.root_rebind_refuse_running(&from, &to, "apply")?;
        root_rebind::verify_identity_evidence(
            &PathBuf::from(&to),
            &receipt.receipt.identity_evidence,
            cancellation,
        )?;
        if cancellation.load(Ordering::Relaxed) {
            return Err(invalid("root rebind canceled before mutation"));
        }
        verify_prepared_backups(&receipt)?;
        root_rebind::reject_unrecorded_feature_match(paths, &receipt.receipt)?;
        let entry = (receipt.receipt.status.clone(), receipt.receipt.phase.clone());
        receipt.receipt.status = "applying".to_string();
        receipt.receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
        observe("apply:status_applying");

        if receipt.receipt.phase == "backups_verified" {
            set_phase(paths, &mut receipt, "database_applying", observe)?;
        }
        if receipt.receipt.phase == "database_applying" {
            // The store writer lock is the SQLite IMMEDIATE reservation: queue claims and every
            // queue writer wait until the recorded rows are published and verified, or set back.
            let outcome = (|| {
                let _writer = self.root_rebind_writes().map_err(PhaseFailure::Unchanged)?;
                self.root_rebind_refuse_running(&from, &to, "apply").map_err(PhaseFailure::Unchanged)?;
                let current = self.root_rebind_collect(&from, &to).map_err(PhaseFailure::Unchanged)?;
                reject_stale_snapshot(&receipt.receipt, current).map_err(PhaseFailure::Unchanged)?;
                self.root_rebind_write_changes(&receipt.receipt.affected_rows, true, None, observe)
            })();
            settle_phase(paths, &mut receipt, &entry, outcome)?;
            observe("apply:database_written");
            set_phase(paths, &mut receipt, "database_applied", observe)?;
        }

        if receipt.receipt.phase == "database_applied" {
            set_phase(paths, &mut receipt, "feature_config_applying", observe)?;
        }
        if receipt.receipt.phase == "feature_config_applying" {
            {
                let _writer = self.root_rebind_writes()?;
                self.root_rebind_refuse_running(&from, &to, "apply")?;
                root_rebind::reject_unrecorded_feature_match(paths, &receipt.receipt)?;
                root_rebind::apply_recorded_feature_change(paths, &receipt.receipt.affected_rows, true)?;
                root_rebind::verify_recorded_feature_state(paths, &receipt.receipt.affected_rows, true)?;
            }
            observe("apply:feature_config_written");
            set_phase(paths, &mut receipt, "feature_config_applied", observe)?;
        }

        if receipt.receipt.phase == "feature_config_applied" {
            set_phase(paths, &mut receipt, "alias_activating", observe)?;
        }
        if receipt.receipt.phase == "alias_activating" || receipt.receipt.phase == "alias_activated" {
            // Hold the store writer from the last stale-snapshot check through alias and receipt
            // publication, as the SQLite build holds its write reservation.
            let _writer = self.root_rebind_writes()?;
            self.root_rebind_refuse_running(&from, &to, "apply")?;
            reject_stale_snapshot(&receipt.receipt, self.root_rebind_collect(&from, &to)?)?;
            let base = receipt.receipt.clone();
            config::with_feature_storage_roots_config_lock(paths, |feature_config| {
                root_rebind::reject_unrecorded_feature_match_config(feature_config, &base)?;
                root_rebind::activate_receipt_alias(paths, &base)?;
                observe("apply:alias_written");
                receipt.receipt.phase = "alias_activated".to_string();
                receipt.receipt.status = "applied".to_string();
                receipt.receipt.updated_at_ms = now_ms();
                write_receipt(paths, &receipt)?;
                Ok(())
            })?;
        }
        Ok(receipt)
    }

    /// The SQLite `rollback_root_rebind` against the store. Restored values come from the
    /// verified SurrealDB row backup, or from the receipt's recorded originals when that backup
    /// file is gone (the SQLite build always restores the recorded originals).
    pub fn desktop_root_rebind_rollback(&self, paths: &AppPaths, receipt_id: &str) -> Result<SurrealRootRebindReceipt> {
        self.desktop_root_rebind_rollback_observed(paths, receipt_id, &no_observer)
    }

    /// `desktop_root_rebind_rollback` with a hook called at each durable step boundary.
    pub fn desktop_root_rebind_rollback_observed(
        &self,
        paths: &AppPaths,
        receipt_id: &str,
        observe: &dyn Fn(&str) -> bool,
    ) -> Result<SurrealRootRebindReceipt> {
        let _operation_guard = operation_lock()?;
        let mut receipt = load_v5_receipt(paths, receipt_id, "rollback")?;
        if !matches!(
            receipt.receipt.status.as_str(),
            "prepared" | "applying" | "applied" | "rolling_back" | "rolled_back"
        ) {
            return Err(invalid("root rebind receipt is not rollback-capable"));
        }
        let (from, to) = (receipt.receipt.from_root.clone(), receipt.receipt.to_root.clone());
        self.root_rebind_refuse_running(&from, &to, "rollback")?;
        let restore = verify_store_backup(&receipt, true)?;
        let entry = (receipt.receipt.status.clone(), receipt.receipt.phase.clone());

        // Persist rollback intent before touching either store. Every side effect below is
        // idempotent and reconciles actual values, never the possibly stale receipt phase.
        receipt.receipt.status = "rolling_back".to_string();
        receipt.receipt.phase = "rolling_back".to_string();
        receipt.receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
        observe("rollback:rolling_back");

        let outcome = (|| {
            let _writer = self.root_rebind_writes().map_err(PhaseFailure::Unchanged)?;
            self.root_rebind_refuse_running(&from, &to, "rollback").map_err(PhaseFailure::Unchanged)?;
            self.root_rebind_write_changes(&receipt.receipt.affected_rows, false, restore.as_ref(), observe)
        })();
        settle_phase(paths, &mut receipt, &entry, outcome)?;
        observe("rollback:database_restored");
        {
            // A second writer hold spans the non-database rollback surfaces, as in SQLite.
            let _writer = self.root_rebind_writes()?;
            self.root_rebind_refuse_running(&from, &to, "rollback")?;
            root_rebind::apply_recorded_feature_change(paths, &receipt.receipt.affected_rows, false)?;
            root_rebind::verify_recorded_feature_state(paths, &receipt.receipt.affected_rows, false)?;
            observe("rollback:feature_config_restored");
            root_rebind::remove_receipt_alias(paths, &receipt.receipt.id)?;
        }
        observe("rollback:alias_removed");
        receipt.receipt.status = "rolled_back".to_string();
        receipt.receipt.phase = "rolled_back".to_string();
        receipt.receipt.updated_at_ms = now_ms();
        write_receipt(paths, &receipt)?;
        Ok(receipt)
    }

    /// The SQLite `reconcile_incomplete_root_rebinds`: resume interrupted v5 operations and repair
    /// a missing alias. Completed receipts are observed, never republished; prepared ones stay inert.
    /// A SQLite-era (v4) receipt that is complete with its exact alias is reported as it is; any
    /// other unfinished v4 receipt is reported as skipped, with what the operator can do, and
    /// recovery continues with the remaining receipts.
    pub fn desktop_root_rebind_recover(&self, paths: &AppPaths) -> Result<Vec<Value>> {
        self.desktop_root_rebind_recover_observed(paths, &no_observer)
    }

    /// `desktop_root_rebind_recover` with a hook called at each durable step boundary.
    pub fn desktop_root_rebind_recover_observed(
        &self,
        paths: &AppPaths,
        observe: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<Value>> {
        let mut reconciled = Vec::new();
        for receipt in root_rebind::list_root_rebind_receipts(paths)? {
            let resumable = matches!(receipt.status.as_str(), "applying" | "applied" | "rolling_back");
            if !resumable {
                continue;
            }
            if receipt.schema_version == root_rebind::ROOT_REBIND_RECEIPT_SCHEMA_VERSION {
                reconciled.push(sqlite_era_recovery_outcome(paths, &receipt));
                continue;
            }
            // Other schemas reach apply/rollback, which refuse them as stale like the SQLite build.
            let cancellation = AtomicBool::new(false);
            let value = if receipt.status == "applying" {
                self.desktop_root_rebind_apply_observed(paths, &receipt.id, &cancellation, observe)?
            } else if receipt.status == "applied" {
                let completed = if receipt.schema_version == SURREAL_ROOT_REBIND_RECEIPT_SCHEMA_VERSION {
                    completed_v5_receipt(paths, &receipt.id)?
                } else {
                    None
                };
                match completed {
                    Some(completed) => completed,
                    None => self.desktop_root_rebind_apply_observed(paths, &receipt.id, &cancellation, observe)?,
                }
            } else {
                self.desktop_root_rebind_rollback_observed(paths, &receipt.id, observe)?
            };
            reconciled.push(serde_json::to_value(value)?);
        }
        Ok(reconciled)
    }
}

/// End of a database phase. When the phase changed no recorded row, the receipt goes back to the
/// status and phase it had before the call, so recovery does not retry an operation that left
/// nothing to finish; an unsettled phase stays in progress for Reconcile.
fn settle_phase(
    paths: &AppPaths,
    receipt: &mut SurrealRootRebindReceipt,
    entry: &(String, String),
    outcome: std::result::Result<(), PhaseFailure>,
) -> Result<()> {
    match outcome {
        Ok(()) => Ok(()),
        Err(PhaseFailure::Unsettled(error)) => Err(error),
        Err(PhaseFailure::Unchanged(error)) => {
            let message = match error {
                EngineError::InstallFailed(message) => message,
                other => other.to_string(),
            };
            receipt.receipt.status = entry.0.clone();
            receipt.receipt.phase = entry.1.clone();
            receipt.receipt.updated_at_ms = now_ms();
            match write_receipt(paths, receipt) {
                Ok(_) => Err(invalid(format!(
                    "{message}. The receipt is back to {}/{}",
                    entry.0, entry.1
                ))),
                Err(write_error) => Err(invalid(format!(
                    "{message}. The receipt could not be set back to {}/{} ({write_error})",
                    entry.0, entry.1
                ))),
            }
        }
    }
}

fn set_phase(
    paths: &AppPaths,
    receipt: &mut SurrealRootRebindReceipt,
    phase: &str,
    observe: &dyn Fn(&str) -> bool,
) -> Result<()> {
    receipt.receipt.phase = phase.to_string();
    receipt.receipt.updated_at_ms = now_ms();
    write_receipt(paths, receipt)?;
    observe(&format!("apply:{phase}"));
    Ok(())
}

/// The prepared row backup must hold exactly the recorded rows, each with its recorded original.
fn verify_store_rows_cover(document: &StoreRowsDocument, changes: &[RootRebindRowChange]) -> Result<()> {
    let records = document
        .rows
        .iter()
        .map(|row| ((row.surface.as_str(), row.row_id.as_str()), &row.record))
        .collect::<HashMap<_, _>>();
    let recorded = changes
        .iter()
        .filter(|change| change.surface != FEATURE_SURFACE)
        .map(|change| (change.surface.as_str(), change.row_id.as_str()))
        .collect::<BTreeSet<_>>();
    if records.len() != document.rows.len()
        || records.len() != recorded.len()
        || recorded.iter().any(|key| !records.contains_key(key))
    {
        return Err(invalid(
            "root rebind SurrealDB row backup does not hold exactly the prepared rows",
        ));
    }
    for change in changes.iter().filter(|change| change.surface != FEATURE_SURFACE) {
        let record = records[&(change.surface.as_str(), change.row_id.as_str())];
        if field_text(record, &change.field) != Some(change.original_value.as_str()) {
            return Err(invalid(format!(
                "root rebind row changed while its backup was written: {}:{}; prepare again",
                change.surface, change.row_id
            )));
        }
    }
    Ok(())
}

/// Reopen the SurrealDB row backup, verify its hash and that it holds exactly the prepared rows
/// with their recorded originals, and return the values a rollback restores.
///
/// With `allow_missing` (rollback), a backup file that no longer exists yields `None`: rollback
/// then restores the receipt's recorded originals, which is what the SQLite build always
/// restores, and the backup proved them equal at prepare. A backup that exists but no longer
/// matches its recorded hash or the receipt is still refused: the file beside the receipt was
/// rewritten or damaged after prepare, so neither it nor the receipt next to it can be trusted
/// to say what the rows held before the rebind until the operator has looked.
fn verify_store_backup(
    receipt: &SurrealRootRebindReceipt,
    allow_missing: bool,
) -> Result<Option<HashMap<ChangeKey, String>>> {
    let backup = &receipt.store_backup;
    if !backup.verified
        || backup.format != STORE_ROWS_FORMAT
        || backup.rows_path.trim().is_empty()
        || backup.rows_sha256.trim().is_empty()
    {
        return Err(invalid("root rebind SurrealDB row backup is not verified"));
    }
    let bytes = match std::fs::read(&backup.rows_path) {
        Ok(bytes) => bytes,
        Err(error) if allow_missing && error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(invalid(format!(
                "root rebind SurrealDB row backup is missing at {}: {error}",
                backup.rows_path
            )))
        }
    };
    if sha256_hex(&bytes) != backup.rows_sha256 {
        return Err(invalid(format!(
            "root rebind SurrealDB row backup hash changed after prepare: {}",
            backup.rows_path
        )));
    }
    let document: StoreRowsDocument = serde_json::from_slice(&bytes)?;
    if document.format != STORE_ROWS_FORMAT
        || document.receipt_id != receipt.receipt.id
        || document.from_root != receipt.receipt.from_root
        || document.to_root != receipt.receipt.to_root
        || document.rows.len() as u64 != backup.row_count
    {
        return Err(invalid(format!(
            "root rebind SurrealDB row backup does not belong to this receipt: {}",
            backup.rows_path
        )));
    }
    verify_store_rows_cover(&document, &receipt.receipt.affected_rows)?;
    let records = document
        .rows
        .iter()
        .map(|row| ((row.surface.as_str(), row.row_id.as_str()), &row.record))
        .collect::<HashMap<_, _>>();
    let mut restore = HashMap::new();
    for change in receipt
        .receipt
        .affected_rows
        .iter()
        .filter(|change| change.surface != FEATURE_SURFACE)
    {
        let record = records[&(change.surface.as_str(), change.row_id.as_str())];
        let value = field_text(record, &change.field).ok_or_else(|| {
            invalid(format!(
                "root rebind SurrealDB row backup has no value for {}:{}",
                change.surface, change.row_id
            ))
        })?;
        restore.insert(change_key(change), value.to_owned());
    }
    Ok(Some(restore))
}

/// The v5 counterpart of the SQLite `verify_prepared_backups`.
fn verify_prepared_backups(receipt: &SurrealRootRebindReceipt) -> Result<()> {
    if receipt.receipt.backup.sqlite_integrity != SQLITE_NOT_USED
        || !receipt.receipt.backup.feature_config_verified
    {
        return Err(invalid(
            "root rebind backups are not independently verified",
        ));
    }
    verify_store_backup(receipt, false)?;
    root_rebind::verify_feature_and_alias_backups(&receipt.receipt)
}

/// The SQLite `completed_rebind_with_matching_alias` for a v5 receipt.
fn completed_v5_receipt(paths: &AppPaths, id: &str) -> Result<Option<SurrealRootRebindReceipt>> {
    let _operation_guard = operation_lock()?;
    let current = read_v5_receipt(paths, id)?;
    let base = &current.receipt;
    if base.schema_version != SURREAL_ROOT_REBIND_RECEIPT_SCHEMA_VERSION
        || base.status != "applied"
        || base.phase != "alias_activated"
    {
        return Ok(None);
    }
    if root_rebind::receipt_alias_is_exact(paths, base)? {
        return Ok(Some(current));
    }
    Ok(None)
}

/// A SQLite-era receipt that finished with its exact alias in place: observed read-only.
fn completed_sqlite_era_receipt(
    paths: &AppPaths,
    receipt: &RootRebindReceipt,
) -> Result<Option<RootRebindReceipt>> {
    let completed = |value: &RootRebindReceipt| {
        value.schema_version == root_rebind::ROOT_REBIND_RECEIPT_SCHEMA_VERSION
            && value.status == "applied"
            && value.phase == "alias_activated"
    };
    if !completed(receipt) {
        return Ok(None);
    }
    let _operation_guard = operation_lock()?;
    let current = root_rebind::root_rebind_receipt_status(paths, &receipt.id)?;
    if !completed(&current) {
        return Ok(None);
    }
    if root_rebind::receipt_alias_is_exact(paths, &current)? || sqlite_era_alias_matches(paths, &current)? {
        return Ok(Some(current));
    }
    Ok(None)
}

/// Two spellings of one absolute path: equal, or equal after the SQLite rebind's normalization
/// (`\\?\` and `\\?\UNC\` prefixes, slash direction, ASCII case).
fn same_path(left: &str, right: &str) -> bool {
    left == right
        || matches!(
            (root_rebind::canonical_root_components(left), root_rebind::canonical_root_components(right)),
            (Ok(left), Ok(right)) if left == right
        )
}

/// The exact-alias test for a SQLite-era receipt, with its `receipt_path` compared as a path. The
/// SQLite desktop spelled the profile `C:\...`; this build opens it through its canonical
/// `\\?\C:\...` spelling, so the same receipt file is written two ways. Read-only.
fn sqlite_era_alias_matches(paths: &AppPaths, receipt: &RootRebindReceipt) -> Result<bool> {
    let aliases = root_rebind::load_root_aliases(paths)?;
    let expected_receipt_path = paths
        .root_rebind_receipts_dir()
        .join(format!("{}.json", receipt.id))
        .to_string_lossy()
        .to_string();
    let matching = aliases.aliases.iter().filter(|alias| alias.id == receipt.id).collect::<Vec<_>>();
    Ok(aliases.schema_version == root_rebind::ROOT_ALIAS_SCHEMA_VERSION
        && matches!(matching.as_slice(), [alias] if alias.status == "active"
            && alias.from_root == receipt.from_root
            && alias.to_root == receipt.to_root
            && alias.verified_at_ms == receipt.target_verified_at_ms
            && same_path(&alias.receipt_path, &expected_receipt_path)))
}

#[cfg(all(test, windows))]
#[path = "surreal_root_rebind_store_tests.rs"]
mod root_rebind_store_tests;
