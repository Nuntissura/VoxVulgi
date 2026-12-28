//! Durable, suggestion-only Sourcebook still runs (WP-0391).

use std::time::Duration;

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_journal::canonical_sha256;
use voxvulgi_kernel::{text::text, CancelFlag, ErrorCode, ItemId, OperationId, SaveGate, SbError, StorePort};

use crate::face_review::{
    self, analysis_key, gallery_key, is_digest, Analysis, Source, ANALYSIS_CAS_GUARDS,
    ANALYSIS_CAS_WRITE, SOURCE_GUARDS,
};
use crate::port::read_last;

pub const JOB_KIND: &str = "sourcebook_still_analysis_v1";
pub const MAX_PAGE_ROWS: usize = 64;
const MAX_SELECTION_BYTES: usize = 16 * 1024;

pub const SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_face_still_run TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_face_still_item TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_face_still_control TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_still_run_job ON sb_face_still_run FIELDS job_key UNIQUE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_still_run_actor ON sb_face_still_run FIELDS workspace_key, actor_key, actor_verified, created_at_ms, run_key;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_still_item_asset ON sb_face_still_item FIELDS run_key, item_key UNIQUE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_face_still_item_position ON sb_face_still_item FIELDS run_key, position UNIQUE;",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub model_generation: String,
    pub policy_revision: String,
    pub index_watermark: String,
    pub gallery_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRequest {
    pub workspace: String,
    pub run_id: String,
    pub job_id: String,
    pub actor: String,
    pub actor_verified: bool,
    pub profile: Profile,
    pub selection_stamp: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobFence {
    pub attempt_no: i64,
    pub claim_nonce: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceStamp {
    pub content: String,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InitialDisposition {
    Ready,
    Unavailable,
    Changed,
    Unverified,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestEntry {
    pub item_id: String,
    pub source: Option<SourceStamp>,
    pub initial: InitialDisposition,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageRequest {
    pub workspace: String,
    pub run_id: String,
    pub expected_revision: u64,
    pub after: Option<String>,
    pub next: Option<String>,
    pub entries: Vec<ManifestEntry>,
    pub complete: bool,
    pub fence: JobFence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Running,
    Paused,
    Cancelled,
    Complete,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub analyzed: u64,
    pub reused: u64,
    pub unavailable: u64,
    pub changed: u64,
    pub unverified: u64,
    pub failed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub request: RunRequest,
    pub phase: Phase,
    pub revision: u64,
    pub manifest_cursor: Option<String>,
    pub manifest_complete: bool,
    pub manifest_len: u64,
    pub next_position: u64,
    pub counts: Counts,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestItem {
    pub position: u64,
    pub entry: ManifestEntry,
    pub receipt: Option<ItemReceipt>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Analyzed { analysis: Analysis, expected_rev: u64 },
    Reused { analysis_revision: u64 },
    Unavailable,
    Changed { observed_content: Option<String> },
    Unverified,
    Failed { code: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettleRequest {
    pub workspace: String,
    pub run_id: String,
    pub expected_revision: u64,
    pub position: u64,
    pub item_id: String,
    pub observed_source: Option<SourceStamp>,
    pub outcome: Outcome,
    pub fence: JobFence,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Disposition {
    Analyzed { analysis_revision: u64, coverage_complete: bool },
    Reused { analysis_revision: u64 },
    Unavailable,
    Changed { observed_content: Option<String> },
    Unverified,
    Failed { code: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemReceipt {
    pub run_id: String,
    pub position: u64,
    pub item_id: String,
    pub source: Option<SourceStamp>,
    pub observed_source: Option<SourceStamp>,
    pub attempt_no: i64,
    pub run_revision: u64,
    pub disposition: Disposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Pause,
    Resume,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRequest {
    pub workspace: String,
    pub run_id: String,
    pub expected_revision: u64,
    pub actor: String,
    pub actor_verified: bool,
    pub operation_id: String,
    pub action: Control,
}

#[derive(Deserialize)]
struct StoredRun {
    request_json: String,
    phase: Phase,
    revision: u64,
    manifest_cursor: Option<String>,
    manifest_complete: bool,
    manifest_len: u64,
    next_position: u64,
    counts: Counts,
    last_page: Option<String>,
}

impl StoredRun {
    fn public(&self) -> Result<Run, SbError> {
        if self.next_position > self.manifest_len
            || (self.phase == Phase::Complete
                && (!self.manifest_complete || self.next_position != self.manifest_len))
            || self.counts.total() != Some(self.next_position)
        {
            return Err(bad_record());
        }
        Ok(Run {
            request: self.binding()?,
            phase: self.phase,
            revision: self.revision,
            manifest_cursor: self.manifest_cursor.clone(),
            manifest_complete: self.manifest_complete,
            manifest_len: self.manifest_len,
            next_position: self.next_position,
            counts: self.counts.clone(),
        })
    }

    fn binding(&self) -> Result<RunRequest, SbError> {
        decode(&self.request_json)
    }
}

#[derive(Deserialize)]
struct StoredItem {
    position: u64,
    entry_json: String,
    receipt_json: Option<String>,
    receipt_hash: Option<String>,
}

impl StoredItem {
    fn public(&self) -> Result<ManifestItem, SbError> {
        Ok(ManifestItem {
            position: self.position,
            entry: decode(&self.entry_json)?,
            receipt: self.receipt_json.as_deref().map(decode).transpose()?,
        })
    }
}

impl Counts {
    fn total(&self) -> Option<u64> {
        [self.analyzed, self.reused, self.unavailable, self.changed, self.unverified, self.failed]
            .into_iter().try_fold(0_u64, u64::checked_add)
    }

    fn increment(&self, disposition: &Disposition) -> Self {
        let mut next = self.clone();
        match disposition {
            Disposition::Analyzed { .. } => next.analyzed += 1,
            Disposition::Reused { .. } => next.reused += 1,
            Disposition::Unavailable => next.unavailable += 1,
            Disposition::Changed { .. } => next.changed += 1,
            Disposition::Unverified => next.unverified += 1,
            Disposition::Failed { .. } => next.failed += 1,
        }
        next
    }
}

fn decode<T: DeserializeOwned>(content: &str) -> Result<T, SbError> {
    serde_json::from_str(content).map_err(|_| bad_record())
}

fn bad_record() -> SbError {
    SbError::new(ErrorCode::StoreRefused, "A stored still run or item is unreadable.")
}

fn stale() -> SbError {
    SbError::new(ErrorCode::RevConflict, "The still run or its source changed; reload its saved state.")
}

fn missing() -> SbError {
    SbError::new(ErrorCode::NotFound, "No still run or item matches the request.")
}

fn checked_position(value: u64) -> Result<u64, SbError> {
    if i64::try_from(value).is_err() {
        return Err(SbError::invalid_input("The still run position exceeds the store limit."));
    }
    Ok(value)
}

fn actor_valid(actor: &str) -> Result<(), SbError> {
    if actor.trim().is_empty() || actor.len() > 80 || actor.chars().any(char::is_control) {
        return Err(SbError::invalid_input("Use a stable still run actor."));
    }
    Ok(())
}

fn validate_source(stamp: &SourceStamp) -> Result<(), SbError> {
    if !is_digest(&stamp.content) {
        return Err(SbError::invalid_input("A still manifest source needs a verified content hash."));
    }
    checked_position(stamp.revision)?;
    Ok(())
}

fn validate_fence(fence: &JobFence) -> Result<(), SbError> {
    if fence.attempt_no < 0
        || fence.claim_nonce.len() != 32
        || !fence.claim_nonce.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(SbError::invalid_input("Use the worker's claimed still job attempt."));
    }
    Ok(())
}

fn check_workspace(port: &dyn StorePort, workspace: &str) -> Result<(), SbError> {
    ItemId::try_from(workspace)?;
    if face_review::workspace(port)? != workspace {
        return Err(stale());
    }
    Ok(())
}

fn stored_run(port: &dyn StorePort, workspace: &str, run_id: &str) -> Result<Option<StoredRun>, SbError> {
    check_workspace(port, workspace)?;
    ItemId::try_from(run_id)?;
    let row: Option<StoredRun> = read_last(port, "
SELECT * FROM ONLY type::record('sb_face_still_run', $st_run) WHERE workspace_key = <string>$st_workspace;",
        json!({"st_workspace": workspace, "st_run": run_id}))?;
    if let Some(row) = &row {
        let binding = row.binding()?;
        if binding.workspace != workspace || binding.run_id != run_id {
            return Err(bad_record());
        }
    }
    Ok(row)
}

pub fn read_run(port: &dyn StorePort, workspace: &str, run_id: &str) -> Result<Option<Run>, SbError> {
    stored_run(port, workspace, run_id)?.map(|row| row.public()).transpose()
}

pub fn latest_run(
    port: &dyn StorePort, workspace: &str, actor: &str, actor_verified: bool,
) -> Result<Option<Run>, SbError> {
    check_workspace(port, workspace)?;
    actor_valid(actor)?;
    let rows: Vec<StoredRun> = read_last(port, "
SELECT * FROM sb_face_still_run WITH INDEX idx_sb_face_still_run_actor
    WHERE workspace_key = <string>$st_workspace AND actor_key = string::slice($st_actor, 1)
        AND actor_verified = $st_actor_verified
    ORDER BY created_at_ms DESC, run_key DESC LIMIT 1;",
        json!({"st_workspace": workspace, "st_actor": text(actor), "st_actor_verified": actor_verified}))?;
    let run = rows.first().map(StoredRun::public).transpose()?;
    if run.as_ref().is_some_and(|run| run.request.workspace != workspace || run.request.actor != actor
        || run.request.actor_verified != actor_verified)
    {
        return Err(bad_record());
    }
    Ok(run)
}

fn item_key(run_id: &str, position: u64) -> String {
    format!("{run_id}.{position}")
}

fn stored_item(
    port: &dyn StorePort, workspace: &str, run_id: &str, position: u64,
) -> Result<Option<StoredItem>, SbError> {
    checked_position(position)?;
    read_last(port, "
SELECT position, entry_json, receipt_json, receipt_hash FROM ONLY type::record('sb_face_still_item', $st_item_key)
    WHERE workspace_key = <string>$st_workspace AND run_key = <string>$st_run;",
        json!({"st_workspace": workspace, "st_run": run_id, "st_item_key": item_key(run_id, position)}))
}

pub fn read_item(
    port: &dyn StorePort, workspace: &str, run_id: &str, position: u64,
) -> Result<Option<ManifestItem>, SbError> {
    if stored_run(port, workspace, run_id)?.is_none() {
        return Err(missing());
    }
    stored_item(port, workspace, run_id, position)?.map(|row| row.public()).transpose()
}

pub fn next_item(port: &dyn StorePort, workspace: &str, run_id: &str) -> Result<Option<ManifestItem>, SbError> {
    let run = read_run(port, workspace, run_id)?.ok_or_else(missing)?;
    if run.phase != Phase::Running || !run.manifest_complete {
        return Ok(None);
    }
    let item = stored_item(port, workspace, run_id, run.next_position)?
        .ok_or_else(bad_record)?.public()?;
    if item.receipt.is_some() {
        return Err(stale());
    }
    Ok(Some(item))
}

pub fn list_items(
    port: &dyn StorePort, workspace: &str, run_id: &str, start: u64, limit: usize,
) -> Result<Vec<ManifestItem>, SbError> {
    checked_position(start)?;
    if !(1..=MAX_PAGE_ROWS).contains(&limit) {
        return Err(SbError::invalid_input("Request 1 to 64 still manifest items."));
    }
    if stored_run(port, workspace, run_id)?.is_none() {
        return Err(missing());
    }
    let rows: Vec<StoredItem> = read_last(port, "
SELECT position, entry_json, receipt_json, receipt_hash FROM sb_face_still_item
    WITH INDEX idx_sb_face_still_item_position
    WHERE run_key = <string>$st_run AND workspace_key = <string>$st_workspace AND position >= $st_start
    ORDER BY position LIMIT $st_limit;",
        json!({"st_workspace": workspace, "st_run": run_id, "st_start": start, "st_limit": limit}))?;
    rows.iter().map(StoredItem::public).collect()
}

fn accepted(port: &dyn StorePort, sql: &str, mut params: Value) -> Result<(), SbError> {
    let mut matched = None;
    port.with_engine_write_lock(&mut || {
        matched = port.commit(sql, std::mem::take(&mut params))?.last().and_then(Value::as_bool);
        Ok(())
    })?;
    match matched {
        Some(true) => Ok(()),
        Some(false) => Err(stale()),
        None => Err(bad_record()),
    }
}

pub fn create(port: &dyn StorePort, request: &RunRequest) -> Result<Run, SbError> {
    ItemId::try_from(request.job_id.as_str())?;
    let run_id = OperationId::try_from(request.run_id.as_str())?;
    ItemId::try_from(request.profile.policy_revision.as_str())?;
    ItemId::try_from(request.profile.index_watermark.as_str())?;
    actor_valid(&request.actor)?;
    checked_position(request.profile.gallery_revision)?;
    if run_id.as_str() != request.run_id || request.job_id != format!("sourcebook-still-{}", request.run_id)
        || !is_digest(&request.profile.model_generation)
        || request.selection_stamp.is_empty() || request.selection_stamp.len() > MAX_SELECTION_BYTES
    {
        return Err(SbError::invalid_input("Pin the still model, selection and scheduler job before creating a run."));
    }
    if let Some(run) = read_run(port, &request.workspace, &request.run_id)? {
        return matching_run(run, request);
    }
    let commit = accepted(port, "
LET $st_current = SELECT VALUE <string>store_id FROM ONLY type::record('sb_meta', 'store');
LET $st_row = type::record('sb_face_still_run', $st_run);
LET $st_revision = (SELECT VALUE revision FROM ONLY $st_row) ?? -1;
LET $st_allowed = $st_current = <string>$st_workspace AND $st_revision = -1;
IF $st_allowed {
    CREATE $st_row SET workspace_key = <string>$st_workspace, job_key = <string>$st_job,
        run_key = <string>$st_run, actor_key = string::slice($st_actor, 1),
        actor_verified = $st_actor_verified, created_at_ms = $st_now,
        request_json = string::slice($st_request, 1),
        phase = 'running', revision = 0, manifest_complete = false,
        manifest_len = 0, next_position = 0, counts = $st_counts RETURN NONE;
};
RETURN $st_allowed ?? false;", json!({
        "st_workspace": request.workspace, "st_run": request.run_id, "st_job": request.job_id,
        "st_actor": text(&request.actor), "st_actor_verified": request.actor_verified,
        "st_now": voxvulgi_kernel::now_ms(),
        "st_request": text(&json!(request).to_string()), "st_counts": Counts::default(),
    }));
    if let Some(run) = read_run(port, &request.workspace, &request.run_id)? {
        return matching_run(run, request);
    }
    commit?;
    Err(bad_record())
}

fn matching_run(run: Run, request: &RunRequest) -> Result<Run, SbError> {
    if &run.request != request {
        return Err(SbError::new(ErrorCode::OperationReused, "This still run ID already belongs to a different request."));
    }
    Ok(run)
}

fn job_params(run_id: &str) -> Value {
    text(&json!({"run_id": run_id}).to_string())
}

// Check the scheduler ticket and live claim in each mutation transaction. A run can be created
// before its job is enqueued, but an abandoned attempt cannot append or settle an item.
const FENCE_GUARDS: &str = "
LET $st_store = SELECT VALUE <string>store_id FROM ONLY type::record('sb_meta', 'store');
LET $st_record = type::record('sb_face_still_run', $st_run);
LET $st_head = SELECT * FROM ONLY $st_record;
LET $st_job = SELECT status, type, params_json, attempt_no, trial_claim_nonce, trial_still_paused
    FROM ONLY type::record('job', $st_job_key);
LET $st_ticket = SELECT job_id, attempt_no FROM ONLY type::record('trial_worker_ticket', $st_job_key);
LET $st_claim_ok = $st_store = <string>$st_workspace AND $st_head.workspace_key = <string>$st_workspace
    AND $st_head.revision = $st_expected AND $st_head.phase = 'running' AND $st_job.status = 'running'
    AND $st_head.job_key = $st_job_key AND $st_job.params_json = string::slice($st_params, 1)
    AND $st_job.type = $st_kind AND $st_job.attempt_no = $st_attempt AND $st_job.trial_claim_nonce = $st_nonce
    AND <string>$st_ticket.job_id = $st_head.job_key AND $st_ticket.attempt_no = $st_attempt
    AND ($st_job.trial_still_paused ?? false) = false
    AND meta:surreal_desktop_dispatch_allowed.value = '1'
    AND (meta:trial_worker_paused.value ?? '0') != '1' AND (meta:jobs_queue_paused.value ?? '0') != '1';";

pub fn append_page(port: &dyn StorePort, request: &PageRequest) -> Result<Run, SbError> {
    validate_fence(&request.fence)?;
    checked_position(request.expected_revision.checked_add(1).ok_or_else(stale)?)?;
    if request.entries.len() > MAX_PAGE_ROWS || request.complete != request.next.is_none()
        || (!request.complete && request.next == request.after)
        || request.after.iter().chain(&request.next).any(|cursor| cursor.is_empty() || cursor.len() > 384)
    {
        return Err(SbError::invalid_input("Append a bounded still manifest page with an advancing cursor or a completion marker."));
    }
    let mut ids = std::collections::BTreeSet::new();
    for entry in &request.entries {
        ItemId::try_from(entry.item_id.as_str())?;
        if !ids.insert(&entry.item_id) || (entry.initial == InitialDisposition::Ready && entry.source.is_none()) {
            return Err(SbError::invalid_input("Send distinct still items and a verified source for each ready item."));
        }
        if let Some(source) = &entry.source {
            validate_source(source)?;
        }
    }
    let fingerprint = canonical_sha256(&json!((
        request.expected_revision, &request.after, &request.next, &request.entries, request.complete
    )));
    let stored = stored_run(port, &request.workspace, &request.run_id)?.ok_or_else(missing)?;
    let run = stored.public()?;
    if stored.last_page.as_deref() == Some(fingerprint.as_str()) {
        return Ok(run);
    }
    if run.phase != Phase::Running || run.manifest_complete || run.revision != request.expected_revision
        || run.manifest_cursor != request.after
    {
        return Err(stale());
    }
    let count = checked_position(run.manifest_len.checked_add(request.entries.len() as u64).ok_or_else(bad_record)?)?;
    let entries: Vec<_> = request.entries.iter().enumerate().map(|(index, entry)| {
        let position = run.manifest_len + index as u64;
        json!({"key": item_key(&request.run_id, position), "item": entry.item_id,
            "position": position, "entry_json": text(&json!(entry).to_string())})
    }).collect();
    let cursor = request.next.as_deref().map(text);
    let sql = format!("{FENCE_GUARDS}
LET $st_allowed = $st_claim_ok AND $st_head.manifest_complete = false AND $st_head.manifest_len = $st_previous_len;
IF $st_allowed {{
    FOR $row IN $st_entries {{
        CREATE type::record('sb_face_still_item', $row.key)
        SET workspace_key = <string>$st_workspace, run_key = <string>$st_run, item_key = <string>$row.item,
            position = $row.position, entry_json = string::slice($row.entry_json, 1) RETURN NONE;
    }};
    UPDATE $st_record SET revision += 1, manifest_len = $st_count, manifest_complete = $st_complete,
        manifest_cursor = IF $st_cursor = NULL {{ NULL }} ELSE {{ string::slice($st_cursor, 1) }},
        phase = IF $st_complete AND $st_head.next_position = $st_count {{ 'complete' }} ELSE {{ 'running' }},
        last_page = $st_hash RETURN NONE;
}};
RETURN $st_allowed ?? false;");
    let commit = accepted(port, &sql, json!({
        "st_run": request.run_id, "st_workspace": request.workspace, "st_expected": request.expected_revision,
        "st_attempt": request.fence.attempt_no, "st_nonce": request.fence.claim_nonce, "st_kind": JOB_KIND,
        "st_job_key": run.request.job_id, "st_params": job_params(&request.run_id),
        "st_previous_len": run.manifest_len, "st_count": count, "st_entries": entries, "st_cursor": cursor,
        "st_complete": request.complete, "st_hash": fingerprint,
    }));
    let reopened = stored_run(port, &request.workspace, &request.run_id);
    if let Ok(Some(row)) = &reopened {
        if row.last_page.as_deref() == Some(fingerprint.as_str()) {
            return row.public();
        }
    }
    commit?;
    reopened?;
    Err(stale())
}

fn control_replay(
    port: &dyn StorePort, workspace: &str, key: &str, fingerprint: &str,
) -> Result<bool, SbError> {
    let saved: Option<String> = read_last(port, "
SELECT VALUE request_hash FROM ONLY type::record('sb_face_still_control', $st_control_key)
    WHERE workspace_key = <string>$st_workspace;", json!({"st_workspace": workspace, "st_control_key": key}))?;
    match saved {
        Some(saved) if saved == fingerprint => Ok(true),
        Some(_) => Err(SbError::new(ErrorCode::OperationReused, "This still control operation was already used.")),
        None => Ok(false),
    }
}

pub fn control(port: &dyn StorePort, request: &ControlRequest) -> Result<Run, SbError> {
    actor_valid(&request.actor)?;
    let operation = OperationId::try_from(request.operation_id.as_str())?;
    checked_position(request.expected_revision.checked_add(1).ok_or_else(stale)?)?;
    let mut canonical_request = request.clone();
    canonical_request.operation_id = operation.to_string();
    let fingerprint = canonical_sha256(&json!(canonical_request));
    let key = format!("{}.{}", request.run_id, operation);
    let run = read_run(port, &request.workspace, &request.run_id)?.ok_or_else(missing)?;
    if run.request.actor != request.actor || run.request.actor_verified != request.actor_verified {
        return Err(SbError::new(ErrorCode::NotPermitted, "Use the still run's owning actor."));
    }
    if control_replay(port, &request.workspace, &key, &fingerprint)? {
        return read_run(port, &request.workspace, &request.run_id)?.ok_or_else(missing);
    }
    if run.revision != request.expected_revision {
        return Err(stale());
    }
    let next = match (run.phase, request.action) {
        (Phase::Running, Control::Pause) => Phase::Paused,
        (Phase::Paused | Phase::Running, Control::Resume) => Phase::Running,
        (Phase::Running | Phase::Paused, Control::Cancel) => Phase::Cancelled,
        _ => return Err(stale()),
    };
    let commit = accepted(port, "
LET $st_store = SELECT VALUE <string>store_id FROM ONLY type::record('sb_meta', 'store');
LET $st_record = type::record('sb_face_still_run', $st_run);
LET $head = SELECT * FROM ONLY $st_record;
LET $st_control = type::record('sb_face_still_control', $st_control_key);
LET $st_job = SELECT id, status, type, params_json, attempt_no, trial_still_paused FROM ONLY type::record('job', $st_job_key);
LET $st_ticket = SELECT id, job_id, attempt_no FROM ONLY type::record('trial_worker_ticket', $st_job_key);
LET $unenrolled = $st_job.id = NONE AND $st_ticket.id = NONE AND $head.manifest_len = 0 AND !$head.manifest_complete;
LET $retryable = ($st_job.status = 'failed' OR ($st_job.status = 'queued' AND $st_job.trial_still_paused = true)) AND $st_job.type = $st_kind
    AND $st_job.params_json = string::slice($st_params, 1) AND $st_ticket.job_id = $st_job_key
    AND $st_ticket.attempt_no = $st_job.attempt_no;
LET $allowed = $st_store = <string>$st_workspace AND $head.workspace_key = <string>$st_workspace
    AND $head.revision = $st_expected AND $head.phase = $st_previous AND $head.job_key = $st_job_key
    AND $st_control.id = NONE AND (!$st_requires_recovery OR $retryable OR $unenrolled);
IF $allowed {
    UPDATE $st_record SET revision += 1, phase = $st_next RETURN NONE;
    CREATE $st_control SET workspace_key = <string>$st_workspace, run_key = <string>$st_run,
        actor_key = string::slice($st_actor, 1), actor_verified = $st_actor_verified,
        action = $st_action, revision = $st_expected + 1, request_hash = $st_hash RETURN NONE;
};
RETURN $allowed ?? false;", json!({
        "st_run": request.run_id, "st_workspace": request.workspace, "st_expected": request.expected_revision,
        "st_previous": run.phase, "st_next": next, "st_control_key": key, "st_hash": fingerprint,
        "st_action": request.action, "st_actor": text(&request.actor), "st_actor_verified": request.actor_verified,
        "st_kind": JOB_KIND, "st_job_key": run.request.job_id, "st_params": job_params(&request.run_id),
        "st_requires_recovery": run.phase == Phase::Running && request.action == Control::Resume,
    }));
    let replayed = control_replay(port, &request.workspace, &key, &fingerprint);
    if matches!(&replayed, Ok(true)) {
        return read_run(port, &request.workspace, &request.run_id)?.ok_or_else(missing);
    }
    commit?;
    replayed?;
    Err(stale())
}

enum AnalysisEffect {
    Write(face_review::PreparedAnalysis),
    Reuse { source: Source, revision: u64 },
    None,
}

fn profile_matches(analysis: &Analysis, profile: &Profile, source: &Source, stamp: &SourceStamp) -> bool {
    analysis.source == *source
        && analysis.scope_revision == stamp.revision
        && analysis.gallery_revision == profile.gallery_revision
        && analysis.policy_revision == profile.policy_revision
        && analysis.index_watermark == profile.index_watermark
        && analysis.model_generation == profile.model_generation
}

fn ready_source(
    run: &Run, item: &ManifestItem, request: &SettleRequest,
) -> Result<(Source, SourceStamp), SbError> {
    let stamp = item.entry.source.as_ref().filter(|stamp| Some(*stamp) == request.observed_source.as_ref())
        .ok_or_else(stale)?;
    if item.entry.initial != InitialDisposition::Ready {
        return Err(stale());
    }
    let source = Source {
        workspace: run.request.workspace.clone(),
        asset: item.entry.item_id.clone(),
        content: stamp.content.clone(),
    };
    Ok((source, stamp.clone()))
}

fn prepare_outcome(
    port: &dyn StorePort, run: &Run, item: &ManifestItem, request: &SettleRequest,
) -> Result<(Disposition, AnalysisEffect), SbError> {
    match &request.outcome {
        Outcome::Analyzed { analysis, expected_rev } => {
            let (source, stamp) = ready_source(run, item, request)?;
            checked_position(expected_rev.checked_add(1).ok_or_else(stale)?)?;
            if !profile_matches(analysis, &run.request.profile, &source, &stamp) {
                return Err(stale());
            }
            let prepared = face_review::prepare_analysis(port, analysis, *expected_rev)?;
            Ok((Disposition::Analyzed {
                analysis_revision: prepared.revision, coverage_complete: analysis.coverage_complete,
            }, AnalysisEffect::Write(prepared)))
        }
        Outcome::Reused { analysis_revision } => {
            let (source, stamp) = ready_source(run, item, request)?;
            let row = face_review::read_analysis(port, &source)?.ok_or_else(stale)?;
            row.analysis.validate()?;
            if row.rev != *analysis_revision || !row.analysis.coverage_complete || !row.analysis.held_face_ids.is_empty()
                || !profile_matches(&row.analysis, &run.request.profile, &source, &stamp)
            {
                return Err(stale());
            }
            Ok((Disposition::Reused { analysis_revision: *analysis_revision }, AnalysisEffect::Reuse { source, revision: *analysis_revision }))
        }
        Outcome::Unavailable => Ok((Disposition::Unavailable, AnalysisEffect::None)),
        Outcome::Changed { observed_content } => {
            if observed_content.as_ref().is_some_and(|hash| !is_digest(hash)) {
                return Err(SbError::invalid_input("A changed still needs a verified content hash when one is available."));
            }
            let content_matches = observed_content.as_ref().is_none_or(|hash| {
                item.entry.source.as_ref().is_some_and(|source| &source.content == hash)
            });
            if item.entry.source == request.observed_source && content_matches
                && item.entry.initial != InitialDisposition::Changed
            {
                return Err(stale());
            }
            Ok((Disposition::Changed { observed_content: observed_content.clone() }, AnalysisEffect::None))
        }
        Outcome::Unverified => Ok((Disposition::Unverified, AnalysisEffect::None)),
        Outcome::Failed { code } => {
            ItemId::try_from(code.as_str())?;
            Ok((Disposition::Failed { code: code.clone() }, AnalysisEffect::None))
        }
    }
}

fn replay_item(row: &StoredItem, fingerprint: &str) -> Result<Option<ItemReceipt>, SbError> {
    match (&row.receipt_json, row.receipt_hash.as_deref()) {
        (None, None) => Ok(None),
        (Some(saved), Some(hash)) if hash == fingerprint => decode(saved).map(Some),
        (Some(_), Some(_)) => Err(SbError::new(ErrorCode::OperationReused, "This still item already has a different result.")),
        _ => Err(bad_record()),
    }
}

/// Settles the next member, its analysis projection (if any), and the cursor in one transaction.
/// An acknowledgement can be recovered by rereading the durable item receipt.
pub fn settle(port: &dyn StorePort, request: &SettleRequest) -> Result<ItemReceipt, SbError> {
    validate_fence(&request.fence)?;
    check_workspace(port, &request.workspace)?;
    ItemId::try_from(request.run_id.as_str())?;
    ItemId::try_from(request.item_id.as_str())?;
    let revision = checked_position(request.expected_revision.checked_add(1).ok_or_else(stale)?)?;
    let next_position = checked_position(request.position.checked_add(1).ok_or_else(stale)?)?;
    if let Some(source) = &request.observed_source {
        validate_source(source)?;
    }
    let fingerprint = canonical_sha256(&json!((
        &request.workspace, &request.run_id, request.expected_revision, request.position,
        &request.item_id, &request.observed_source, &request.outcome,
    )));
    let row = stored_item(port, &request.workspace, &request.run_id, request.position)?.ok_or_else(missing)?;
    if let Some(receipt) = replay_item(&row, &fingerprint)? {
        return Ok(receipt);
    }
    let run = read_run(port, &request.workspace, &request.run_id)?.ok_or_else(missing)?;
    let item = row.public()?;
    if run.revision != request.expected_revision || run.phase != Phase::Running || !run.manifest_complete
        || run.next_position != request.position || request.position >= run.manifest_len
        || item.position != request.position || item.entry.item_id != request.item_id
    {
        return Err(stale());
    }
    let (disposition, effect) = prepare_outcome(port, &run, &item, request)?;
    let counts = run.counts.increment(&disposition);
    let receipt = ItemReceipt {
        run_id: request.run_id.clone(), position: item.position, item_id: request.item_id.clone(),
        source: item.entry.source, observed_source: request.observed_source.clone(),
        attempt_no: request.fence.attempt_no, run_revision: revision, disposition,
    };
    let (analysis_guards, analysis_write, mut params) = match effect {
        AnalysisEffect::Write(prepared) => (ANALYSIS_CAS_GUARDS, ANALYSIS_CAS_WRITE, prepared.params),
        AnalysisEffect::Reuse { source, revision } => (ANALYSIS_CAS_GUARDS, "", json!({
            "key": analysis_key(&source), "s": source, "expected": revision, "guards": [],
            "gallery_key": gallery_key(&run.request.workspace), "gallery_rev": run.request.profile.gallery_revision,
            "source_rev": request.observed_source.as_ref().map(|stamp| stamp.revision),
        })),
        AnalysisEffect::None => ("LET $matches = true;", "", json!({})),
    };
    params.as_object_mut().ok_or_else(bad_record)?.extend(json!({
        "st_workspace": request.workspace, "st_run": request.run_id, "st_expected": request.expected_revision,
        "st_job_key": run.request.job_id, "st_params": job_params(&request.run_id), "st_kind": JOB_KIND,
        "st_attempt": request.fence.attempt_no, "st_nonce": request.fence.claim_nonce,
        "st_key": item_key(&request.run_id, item.position), "st_position": item.position,
        "source_item": request.item_id, "st_entry_json": text(&row.entry_json),
        "st_observed": request.observed_source, "st_next": next_position,
        "st_counts": counts, "st_receipt_hash": fingerprint,
        "st_receipt_json": text(&json!(receipt).to_string()),
    }).as_object().ok_or_else(bad_record)?.clone());
    let sql = format!("{FENCE_GUARDS} {SOURCE_GUARDS} {analysis_guards}
LET $st_item_ref = type::record('sb_face_still_item', $st_key);
LET $st_item = SELECT * FROM ONLY $st_item_ref;
LET $st_source_ok = IF $st_observed = NULL {{ !$source_available }} ELSE {{
    $source_available AND $source.hash = $st_observed.content AND $source.rev = $st_observed.revision
}};
LET $st_allowed = $st_claim_ok AND $st_source_ok AND $matches AND $st_head.manifest_complete
    AND $st_head.next_position = $st_position AND $st_head.manifest_len >= $st_next
    AND $st_item.workspace_key = <string>$st_workspace AND $st_item.run_key = <string>$st_run
    AND $st_item.item_key = $source_name AND $st_item.position = $st_position
    AND $st_item.entry_json = string::slice($st_entry_json, 1)
    AND $st_item.receipt_json = NONE AND $st_item.receipt_hash = NONE;
IF $st_allowed {{
    {analysis_write}
    UPDATE $st_item_ref SET receipt_json = string::slice($st_receipt_json, 1), receipt_hash = $st_receipt_hash RETURN NONE;
    UPDATE $st_record SET revision += 1, next_position = $st_next, counts = $st_counts,
        phase = IF $st_head.manifest_len = $st_next {{ 'complete' }} ELSE {{ 'running' }} RETURN NONE;
}};
RETURN $st_allowed ?? false;");
    let commit = {
        // Lock order matches the host save path. Only the bounded commit holds these locks.
        let _save = SaveGate::global().enter(&CancelFlag::new(), Duration::ZERO)?;
        accepted(port, &sql, params)
    };
    let reread = stored_item(port, &request.workspace, &request.run_id, request.position);
    if let Ok(Some(row)) = &reread {
        if let Some(saved) = replay_item(row, &fingerprint)? {
            return Ok(saved);
        }
    }
    commit?;
    reread?;
    Err(stale())
}
