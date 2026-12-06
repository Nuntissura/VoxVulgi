//! The bring-in command table and every command answer (VV-0365-TD-034, TD-049): the host only
//! dispatches the names, starts the two runs and applies the window and Safe Mode facts it passes
//! in [`StartGate`].

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::{CommandDescriptor, Effect, ErrorCode, OperationId, SbError, StorePort};

use crate::fs::JobFs;
use crate::job::{resolve_job, JobLayout};
use crate::preview::{keep_plan, kept_plan, listing_digest, run_preview, seal_report, yyyymmdd, Plan, PreviewInput};
use crate::rows::{all_batches, captures_of_item, read_batches};
use crate::run::{run_inner, AdoptHost, Progress, RunCtx, StartInput};
use crate::shelf::{shelf_days, shelf_page, ShelfCursor, ShelfRequest};
use crate::{is_hex64, PREVIEW_APPROVABLE_MS};

/// The run kind of a preview (`sourcebook.adopt.preview`).
pub const RUN_PREVIEW: &str = "adopt_preview";
/// The run kind of a bring-in (`sourcebook.adopt.start`).
pub const RUN_ADOPT: &str = "adopt";
/// Finished previews whose plans stay approvable (the run table's KEEP_FINISHED).
pub const KEEP_PLANS: usize = 20;

const fn d(name: &'static str, effect: Effect, max_input_bytes: usize, summary: &'static str) -> CommandDescriptor {
    CommandDescriptor { name, effect, max_input_bytes, summary }
}

/// The five commands; the host's registry serves `voxvulgi_sourcebook::commands::DESCRIPTORS`
/// followed by these.
pub const DESCRIPTORS: &[CommandDescriptor] = &[
    d("sourcebook.adopt.preview", Effect::Read, 8 * 1024,
        "Check an old job's folder before bringing it in, writing nothing: {job_root, include_unlisted?}; {run_id}; the run's report is the preview report."),
    d("sourcebook.adopt.start", Effect::Write, 8 * 1024,
        "Bring in the pictures of an approved preview: {preview_run_id, report_hash, copy_allowed, include_unlisted, book_subject_id}; operation_id required (the run id); the window starts it on the installed app; {run_id, batch_id}."),
    d("sourcebook.adopt.batches", Effect::Read, 1024,
        "The old jobs brought in, with counts read from the captures: {}; {batches}."),
    d("sourcebook.adopt.page", Effect::Read, 4 * 1024,
        "One page of a batch's pictures by claimed day, newest first: {batch_id, lane: kept|small|rejects|visible, day, cursor, limit 1..400}; {rows, next_cursor, plan, elapsed_ms}."),
    d("sourcebook.adopt.days", Effect::Read, 1024,
        "A batch's claimed days with their picture counts: {batch_id, lane}; {days, undated, total, elapsed_ms}."),
];

/// A checked preview input: the resolved job.
#[derive(Debug, Clone)]
pub struct PreparedPreview {
    pub job: JobLayout,
    pub include_unlisted: bool,
}

/// What the host knows about a start request.
#[derive(Debug, Clone)]
pub struct StartGate {
    pub now_ms: i64,
    /// The profile runs in Safe Mode.
    pub safe_mode: bool,
    /// The operator's installed profile (not an isolated proof profile).
    pub installed: bool,
    /// The request came from the window (request surface Window).
    pub from_window: bool,
    pub actor: String,
    pub actor_verified: bool,
}

/// The input of `sourcebook.adopt.start`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StartRequest {
    pub preview_run_id: String,
    pub report_hash: String,
    #[serde(default)]
    pub copy_allowed: bool,
    #[serde(default)]
    pub include_unlisted: bool,
    #[serde(default)]
    pub book_subject_id: Option<String>,
}

/// An approved start, ready to run.
#[derive(Debug, Clone)]
pub struct Approved {
    pub run_id: String,
    pub batch_id: String,
    pub plan: Arc<Plan>,
    pub start: StartInput,
}

/// The counts of one batch by lane and how (idx_sb_capture_day: batch_id first).
pub const COUNTS_SQL: &str = "SELECT lane, how, count() AS n FROM sb_capture WHERE batch_id = $b GROUP BY lane, how;";

fn invalid(message: impl Into<String>) -> SbError {
    SbError::invalid_input(message)
}

/// The live bring-in run of each batch in this process (set while `start_run` runs).
fn live() -> &'static Mutex<BTreeMap<String, String>> {
    static LIVE: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// The run id of the batch's live bring-in, if one runs in this process.
pub fn live_run(batch_id: &str) -> Option<String> {
    live().lock().ok()?.get(batch_id).cloned()
}

struct LiveGuard(String);

impl LiveGuard {
    fn enter(batch_id: &str, run_id: &str) -> LiveGuard {
        if let Ok(mut runs) = live().lock() {
            runs.insert(batch_id.to_owned(), run_id.to_owned());
        }
        LiveGuard(batch_id.to_owned())
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        if let Ok(mut runs) = live().lock() {
            runs.remove(&self.0);
        }
    }
}

/// Checks `{job_root, include_unlisted?}` and resolves the job (refusals as sentences, before a run
/// starts).
pub fn prepare_preview(host: &dyn AdoptHost, fs: &dyn JobFs, input: &Value) -> Result<PreparedPreview, SbError> {
    let job_root = input.get("job_root").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())
        .ok_or_else(|| invalid("Choose the old job's folder (job_root)."))?;
    let include_unlisted = input.get("include_unlisted").and_then(Value::as_bool).unwrap_or(false);
    let job = resolve_job(fs, Path::new(job_root), &host.app_data(), &host.data_root())?;
    Ok(PreparedPreview { job, include_unlisted })
}

/// The `adopt_preview` run's work: runs the preview, keeps its plan under the run id, answers
/// (report, trace counts) or (error, report so far).
pub fn preview_run(host: &dyn AdoptHost, fs: &dyn JobFs, prepared: PreparedPreview, ctx: &RunCtx) -> Result<(Value, Value), (SbError, Value)> {
    let data_root = host.data_root();
    let same_volume = host.same_volume(&prepared.job.task_dir, &data_root);
    let input = PreviewInput { job: prepared.job, include_unlisted: prepared.include_unlisted, same_volume, data_root, today_yyyymmdd: yyyymmdd(host.now_ms()) };
    let mut progress = |p: Progress| (ctx.progress)(&p);
    let (mut report, mut plan) = run_preview(fs, host.port(), &input, &ctx.cancel, &mut progress).map_err(|e| (e, Value::Null))?;
    report.data_folder_disk = host.data_folder_disk();
    report.library_pictures_without_scrape_id = host.pictures_without_scrape_id();
    seal_report(&mut report);
    plan.report_hash = report.report_hash.clone();
    plan.finished_at_ms = host.now_ms();
    let counts = json!({
        "pictures": report.pictures.total, "distinct": report.pictures.distinct, "known": report.pictures.known, "to_register": report.pictures.to_register,
        "bytes_hashed": report.bytes.total, "elapsed_ms": report.elapsed_ms,
    });
    host.trace(json!({"run_id": ctx.run_id, "phase": "preview", "pictures": report.pictures.total, "known": report.pictures.known, "bytes_hashed": report.bytes.total, "elapsed_ms": report.elapsed_ms}));
    keep_plan(&ctx.run_id, plan);
    Ok((serde_json::to_value(&report).unwrap_or(Value::Null), counts))
}

/// The approval binding (VV-0365-TD-011), pure, clock in `gate`, in this order: refused over the
/// bridge on the installed profile (NOT_PERMITTED), in Safe Mode, without a kept preview finished
/// within 60 minutes, with another report hash, without `copy_allowed` when the report said not the
/// same disk, and when `fresh_listing_digest` (None: not checked yet) differs from the preview's.
pub fn check_start(plan: Option<&Plan>, request: &StartRequest, fresh_listing_digest: Option<&str>, gate: &StartGate) -> Result<(), SbError> {
    if gate.installed && !gate.from_window {
        return Err(SbError::new(ErrorCode::NotPermitted, "The operator starts a bring-in from the window."));
    }
    if gate.safe_mode {
        return Err(SbError::new(ErrorCode::NotReady, "Bringing in needs normal mode; preview works in Safe Mode."));
    }
    let plan = plan.ok_or_else(|| invalid("This check is no longer kept; check again."))?;
    let age = gate.now_ms - plan.finished_at_ms;
    if !(0..=PREVIEW_APPROVABLE_MS).contains(&age) {
        return Err(invalid("This check is older than 60 minutes; check again."));
    }
    if request.report_hash != plan.report_hash {
        return Err(invalid("The report changed since it was shown; check again."));
    }
    if !plan.same_volume && !request.copy_allowed {
        return Err(invalid("The job and the Sourcebook data folder are not on one disk; tick Copy instead or move the data folder, then check again."));
    }
    if fresh_listing_digest.is_some_and(|fresh| fresh != plan.listing_digest) {
        return Err(invalid("The folder changed since the check; check again."));
    }
    Ok(())
}

/// Parses the start input, finds the kept plan, checks the book's subject, lists the three folders
/// again and applies [`check_start`]; each refusal writes nothing.
pub fn approve_start(host: &dyn AdoptHost, fs: &dyn JobFs, input: &Value, operation_id: &str, gate: &StartGate) -> Result<Approved, SbError> {
    let request: StartRequest = serde_json::from_value(input.clone())
        .map_err(|e| invalid(format!("Send preview_run_id, report_hash, copy_allowed, include_unlisted and book_subject_id ({e}).")))?;
    let run_id = OperationId::try_from(operation_id)?.as_str().to_owned();
    let plan = kept_plan(request.preview_run_id.trim());
    check_start(plan.as_deref(), &request, None, gate)?;
    let plan = plan.ok_or_else(|| invalid("This check is no longer kept; check again."))?;
    if let Some(subject_id) = request.book_subject_id.as_deref() {
        voxvulgi_subjects::check_subject_id(subject_id)?;
        voxvulgi_subjects::reads::subject_row(host.port(), subject_id)?.filter(|s| s.is_active())
            .ok_or_else(|| invalid("The book's subject was deleted or merged; choose another book or No book."))?;
    }
    let fresh = listing_digest(fs, &plan.job)?;
    check_start(Some(&plan), &request, Some(&fresh), gate)?;
    let start = StartInput {
        preview_run_id: request.preview_run_id.trim().to_owned(), report_hash: request.report_hash.clone(), copy_allowed: request.copy_allowed,
        include_unlisted: request.include_unlisted, book_subject_id: request.book_subject_id.clone(), run_id: run_id.clone(),
        actor: gate.actor.clone(), actor_verified: gate.actor_verified,
    };
    Ok(Approved { run_id, batch_id: plan.batch_id.clone(), plan, start })
}

/// The `adopt` run's work: answers (report, trace counts) or (error, report so far). The batch is
/// live in this process while it runs.
pub fn start_run(host: &dyn AdoptHost, fs: &dyn JobFs, approved: Approved, ctx: &RunCtx) -> Result<(Value, Value), (SbError, Value)> {
    let _live = LiveGuard::enter(&approved.batch_id, &approved.run_id);
    let (report, stop) = run_inner(host, fs, &approved.plan, &approved.start, ctx, &ctx.cancel);
    let counts = json!({
        "pictures": report.pictures, "linked": report.linked, "copied": report.copied, "known": report.known, "registered": report.registered,
        "removed_skipped": report.removed_skipped, "changed": report.changed, "failed": report.failed_total, "chunks": report.chunks,
        "max_hold_ms": report.max_hold_ms, "captures_written": report.captures_written,
    });
    let value = serde_json::to_value(&report).unwrap_or(Value::Null);
    match stop {
        None => Ok((value, counts)),
        Some(error) => Err((error, value)),
    }
}

#[derive(Deserialize)]
struct LaneCount {
    #[serde(default)]
    lane: Option<String>,
    #[serde(default)]
    how: Option<String>,
    #[serde(default)]
    n: u64,
}

/// `sourcebook.adopt.batches`: `{batches: [{batch_id, label, format, root_display, state, run_id, book_subject_id, counts: {kept,
/// rejects_hidden, small, known_before, total}, failed, planned, accounts, started_at_ms,
/// finished_at_ms}]}`; a batch whose row says running without a live run here is `stopped`.
pub fn batches_answer(port: &dyn StorePort, _input: &Value) -> Result<Value, SbError> {
    let mut out = Vec::new();
    for batch in all_batches(port)? {
        let counts: Vec<LaneCount> = read_at(port, COUNTS_SQL, json!({"b": batch.batch_id}), 0)?;
        let sum = |pred: &dyn Fn(&LaneCount) -> bool| counts.iter().filter(|c| pred(c)).map(|c| c.n).sum::<u64>();
        let run_id = live_run(&batch.batch_id);
        let state = if batch.state == "running" && run_id.is_none() { "stopped".to_owned() } else { batch.state.clone() };
        let accounts: Vec<Value> = batch.lists["roster"]["handles"].as_array().cloned().unwrap_or_default();
        out.push(json!({
            "batch_id": batch.batch_id, "label": batch.label, "format": batch.format, "root_display": batch.root_display, "state": state, "run_id": run_id,
            "book_subject_id": batch.book_subject_id,
            "counts": {
                "kept": sum(&|c| c.lane.as_deref() == Some("kept")), "rejects_hidden": sum(&|c| c.lane.as_deref() == Some("rejects")),
                "small": sum(&|c| c.lane.as_deref() == Some("small")), "known_before": sum(&|c| c.how.as_deref() == Some("known")), "total": sum(&|_| true),
            },
            "failed": batch.failed, "planned": batch.planned, "accounts": accounts, "started_at_ms": batch.started_at_ms, "finished_at_ms": batch.finished_at_ms,
        }));
    }
    Ok(json!({ "batches": out }))
}

fn batch_of(input: &Value) -> Result<String, SbError> {
    input.get("batch_id").and_then(Value::as_str).map(str::trim).filter(|t| is_hex64(t)).map(str::to_owned)
        .ok_or_else(|| invalid("Send the batch_id of a batch (64 hex characters); reload the batches."))
}

fn lane_of(input: &Value) -> String {
    input.get("lane").and_then(Value::as_str).unwrap_or("visible").trim().to_owned()
}

/// `sourcebook.adopt.page`: `{rows, next_cursor, plan, elapsed_ms}`.
pub fn page_answer(port: &dyn StorePort, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let day = match input.get("day") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|d| *d <= 99_991_231).ok_or_else(|| invalid("Send day as YYYYMMDD, 0 for no date, or null."))? as u32),
    };
    let cursor: Option<ShelfCursor> = match input.get("cursor") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| invalid(format!("Send cursor as {{claim_day, item_id}} or null ({e}).")))?),
    };
    let limit = input.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
    let page = shelf_page(port, &ShelfRequest { batch_id: batch_of(input)?, lane: lane_of(input), day, cursor, limit })?;
    Ok(json!({"rows": page.rows, "next_cursor": page.next_cursor, "plan": page.plan, "elapsed_ms": started.elapsed().as_millis() as u64}))
}

/// `sourcebook.adopt.days`: `{days: [{day, count}], undated, total, elapsed_ms}` (newest first).
pub fn days_answer(port: &dyn StorePort, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let days = shelf_days(port, &batch_of(input)?, &lane_of(input))?;
    let undated = days.iter().find(|(d, _)| *d == 0).map(|(_, n)| *n).unwrap_or(0);
    let total: u64 = days.iter().map(|(_, n)| n).sum();
    let listed: Vec<Value> = days.iter().filter(|(d, _)| *d != 0).map(|(day, count)| json!({"day": day, "count": count})).collect();
    Ok(json!({"days": listed, "undated": undated, "total": total, "elapsed_ms": started.elapsed().as_millis() as u64}))
}

/// `sourcebook.item.get`'s `brought_in` for `{item_id}`: `[{batch_id, label, lane, lanes, claim_day,
/// claim_day_basis, claims_dropped, claims: [row objects]}]` (at most 4; `[]` when none).
pub fn brought_in_answer(port: &dyn StorePort, input: &Value) -> Result<Value, SbError> {
    let item_id = input.get("item_id").and_then(Value::as_str).map(str::trim).filter(|t| voxvulgi_kernel::ItemId::is_valid(t))
        .ok_or_else(|| invalid("Send the item_id of a library item."))?;
    let captures = captures_of_item(port, item_id)?;
    if captures.is_empty() {
        return Ok(json!([]));
    }
    let ids: Vec<String> = captures.iter().map(|c| c.batch_id.clone()).collect();
    let labels: BTreeMap<String, String> = read_batches(port, &ids)?.into_iter().map(|b| (b.batch_id, b.label)).collect();
    let out: Vec<Value> = captures.iter().map(|c| json!({
        "batch_id": c.batch_id, "label": labels.get(&c.batch_id).cloned().unwrap_or_default(), "lane": c.lane, "lanes": c.lanes,
        "claim_day": c.claim_day, "claim_day_basis": c.claim_day_basis, "claims_dropped": c.claims_dropped,
        "claims": serde_json::from_str::<Value>(&c.claims_json).ok().filter(Value::is_array).unwrap_or_else(|| json!([])),
    })).collect();
    Ok(json!(out))
}
