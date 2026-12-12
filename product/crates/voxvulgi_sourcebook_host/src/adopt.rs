//! WP-0365 host side of `voxvulgi_adopt` (VV-0365-TD-035): `AdoptHost` over register-by-hash, the
//! data root, the save sequence and the trace; the five commands; the `adopt_preview` and `adopt`
//! runs. The start is served only from the window outside --agent-headless, never in Safe Mode.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{json, Value};
use voxvulgi_adopt::{AdoptHost, Progress, RealFs, RegisterAdopt, RegisterAnswer, RunCtx, SaveResult, StartGate};
use voxvulgi_annotations::{ItemIdentity, PlanOutcome};
use voxvulgi_engine::paths::free_space_available_bounded;
use voxvulgi_kernel::{now_ms, CancelFlag, SbError, StorePort};

use crate::register::{register_one, RegisterFile, RegisterOutcome};
use crate::runs::{self, Finished};
use crate::{canonical_sha256, new_uuid, save, CommandRequest, Host, ProfileKind, Surface};

/// The host and the actor its saves are attributed to.
pub(crate) struct HostAdopt<'a>(pub &'a Host, pub String);

impl AdoptHost for HostAdopt<'_> {
    fn port(&self) -> &dyn StorePort { self.0.port() }
    fn data_root(&self) -> PathBuf { crate::journal_service::data_root(&self.0.paths) }
    fn app_data(&self) -> PathBuf { self.0.paths.base_dir.clone() }
    fn register(&self, file: &RegisterAdopt) -> Result<RegisterAnswer, SbError> {
        let one = RegisterFile { path: file.path.clone(), sha256: file.scrape_id.clone(), size: file.size };
        match register_one(self.0, &self.0.store, &self.0.paths, &one, false)? {
            RegisterOutcome::Known { item_id } => Ok(RegisterAnswer::Known(item_id)),
            RegisterOutcome::Linked { item_id } => Ok(RegisterAnswer::Linked(item_id)),
            RegisterOutcome::Registered { item_id } => Ok(RegisterAnswer::Registered(item_id)),
            RegisterOutcome::Failed { error, .. } => Err(error),
        }
    }
    fn save(&self, command: &str, op: &str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        let hold = std::cell::Cell::new(0);
        let observe = |row: &Value| hold.set(hold.get().max(row["hold_ms"].as_u64().unwrap_or(0)));
        let (applied, seqs) = match crate::items::host_save_observed(self.0, command, op, &self.1, items, cancel, plan, save::OnStale::Retry, &observe)? {
            save::SaveResult::Applied { seqs, .. } => (true, seqs),
            save::SaveResult::Stored(_) => (false, Vec::new()),
        };
        Ok(SaveResult { applied, seqs, hold_ms: hold.get() })
    }
    fn trace(&self, row: Value) { self.0.emit("sourcebook_adopt", row, "info") }
    /// The engine's bounded free-space probe (lead decision mt04-points); None when it answers nothing.
    fn free_bytes(&self, path: &Path) -> Option<u64> { free_space_available_bounded(&[path.to_path_buf()], Duration::from_secs(3)).pop().flatten() }
    fn same_volume(&self, a: &Path, b: &Path) -> bool { voxvulgi_journal::same_volume(a, b) }
    fn new_ids(&self, n: usize) -> Vec<String> { (0..n).map(|_| new_uuid()).collect() }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> { Ok(crate::items::identities(self.0, ids)?.into_values().map(|(identity, _)| identity).collect()) }
    fn pictures_without_scrape_id(&self) -> u64 { voxvulgi_restore::PictureSource::pictures_without_hash(&crate::restore_host::HostPictures(self.0), None, 20_000).map_or(0, |v| v.len() as u64) }
    /// WP-0367: a Sourcebook fetch job's end checkpoint (decision checkpoint), under the save gate.
    fn checkpoint(&self) -> Result<(), SbError> { self.0.journal().map_or(Ok(()), |journal| crate::binding::checkpoint_now(self.0, &journal, Duration::from_secs(5)).map(drop).map_err(|e| SbError::new(voxvulgi_kernel::ErrorCode::JournalFailed, e))) }
    /// WP-0367: saves on, the safety copy bound or adopted, the last start's capture check finished.
    fn capture_ready(&self) -> Result<(), SbError> { crate::fetch::capture_ready(self.0) }
}

/// A run's work with voxvulgi_adopt's own run context; progress lands in the run table.
fn work(ctx: &runs::RunCtx, run: impl FnOnce(&RunCtx) -> Result<(Value, Value), (SbError, Value)>) -> Result<Finished, (SbError, Value)> {
    let progress = |p: &Progress| ctx.table.update(&ctx.run_id, |r| { r.phase = p.phase; r.progress = json!(p); });
    run(&RunCtx { run_id: ctx.run_id.clone(), cancel: ctx.cancel.clone(), progress: &progress }).map(|(report, counts)| Finished { report, counts })
}

pub(crate) fn dispatch(host: &Host, request: &CommandRequest, input: &Value, actor: &str) -> Result<Value, SbError> {
    let adopt = HostAdopt(host, actor.to_owned());
    match request.command.as_str() {
        "sourcebook.adopt.preview" => {
            let prepared = voxvulgi_adopt::prepare_preview(&adopt, &RealFs, input)?;
            runs::start(host, new_uuid(), voxvulgi_adopt::RUN_PREVIEW, canonical_sha256(input), move |host: &Host, ctx: &runs::RunCtx| {
                work(ctx, |run| voxvulgi_adopt::preview_run(&HostAdopt(host, "voxvulgi".into()), &RealFs, prepared, run))
            })
        }
        "sourcebook.adopt.start" => {
            let op = crate::items::require_operation(request.operation_id.as_deref())?;
            let gate = StartGate {
                now_ms: now_ms(), safe_mode: !host.queue_runs.load(Ordering::SeqCst), installed: host.profile != ProfileKind::Headless,
                from_window: request.surface == Surface::Window, actor: actor.to_owned(), actor_verified: request.actor_verified,
            };
            let approved = voxvulgi_adopt::approve_start(&adopt, &RealFs, input, op.as_str(), &gate)?;
            crate::restore_host::saves_on(host)?;
            let (batch_id, actor) = (approved.batch_id.clone(), actor.to_owned());
            let mut answer = runs::start(host, op.as_str().to_owned(), voxvulgi_adopt::RUN_ADOPT, canonical_sha256(input), move |host: &Host, ctx: &runs::RunCtx| {
                work(ctx, |run| voxvulgi_adopt::start_run(&HostAdopt(host, actor), &RealFs, approved, run))
            })?;
            answer["batch_id"] = json!(batch_id);
            Ok(answer)
        }
        "sourcebook.adopt.batches" => voxvulgi_adopt::batches_answer(host.port(), input),
        "sourcebook.adopt.page" => voxvulgi_adopt::page_answer(host.port(), input),
        "sourcebook.adopt.days" => voxvulgi_adopt::days_answer(host.port(), input),
        _ => Err(SbError::invalid_input("Unknown Sourcebook command.")),
    }
}
