//! The host side of `voxvulgi_restore` (VV-0364-TD-029): the `Saver` (the save sequence, actor
//! `restore` or `voxvulgi`), the `Registrar` (register-by-hash) and the `PictureSource`
//! (available pictures without a hash), and the commands `sourcebook.restore.preview`,
//! `sourcebook.restore.run`, `sourcebook.removed.check` and `sourcebook.pictures.hash`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use voxvulgi_annotations::PlanOutcome;
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, OperationId, SbError};
use voxvulgi_restore::{
    actor_for, damage_report, run_picture_hashing, run_removed_check, run_restore, validate_input, Env, HashLimits, PictureSource,
    Registrar, RemovedMode, RestoreInput, SaveSummary, Saver,
};

use crate::gallery::{IMAGE_EXTENSIONS, KIND_EXPR};
use crate::journal_service::{data_root, mirror_for, PRIMARY_FOLDER};
use crate::port_ext::read_at;
use crate::register::{register_by_hash, RegisterFile, RegisterOutcome};
use crate::runs::{self, Finished, RunCtx};
use crate::save::SaveResult;
use crate::{canonical_sha256, new_uuid, Host};

pub(crate) struct HostSaver<'a>(pub &'a Host);

impl Saver for HostSaver<'_> {
    fn save(&self, command: &'static str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveSummary, SbError> {
        // D10: a restored album key that needs a respace is placed by its member after one.
        let via = crate::collections::HostBulk::new(self.0, actor_for(command), true);
        match crate::collections::save_respacing(&via, command, items, cancel, plan, &|_| {})? {
            SaveResult::Stored(_) => Ok(SaveSummary::default()),
            SaveResult::Applied { seqs, retries, .. } => Ok(SaveSummary { applied: true, seqs, retries }),
        }
    }
}

pub(crate) struct HostRegistrar<'a>(pub &'a Host);

impl Registrar for HostRegistrar<'_> {
    fn register(&self, path: &Path, sha256: &str, size: u64) -> Result<String, SbError> {
        let host = self.0;
        let file = RegisterFile { path: path.to_path_buf(), sha256: sha256.to_owned(), size };
        match register_by_hash(host, &host.store, &host.paths, &[file]).remove(0) {
            RegisterOutcome::Known { item_id } | RegisterOutcome::Linked { item_id } | RegisterOutcome::Registered { item_id } => Ok(item_id),
            RegisterOutcome::Failed { error, .. } => Err(error),
        }
    }
}

pub(crate) struct HostPictures<'a>(pub &'a Host);

/// Available pictures by the gallery kind rule (idx_sb_library_kind_ext), by id after `$after`.
fn pictures_sql() -> String {
    IMAGE_EXTENSIONS.iter().map(|ext| format!(
        "SELECT VALUE [vv_id, media_path] FROM library_item WHERE file_status = 'available' AND {KIND_EXPR} = '{ext}' AND vv_id > $after ORDER BY vv_id LIMIT $limit;\n"
    )).collect()
}

impl PictureSource for HostPictures<'_> {
    fn pictures_without_hash(&self, after: Option<&str>, limit: usize) -> Result<Vec<(String, String)>, SbError> {
        let port = self.0.port();
        let sql = pictures_sql();
        let mut cursor = after.unwrap_or_default().to_owned();
        let mut out: Vec<(String, String)> = Vec::new();
        loop {
            let mut raw: Vec<(String, String)> = Vec::new();
            for result in port.read(&sql, json!({"after": cursor, "limit": limit}))? {
                let rows: Vec<(String, Option<String>)> = serde_json::from_value(result).map_err(|e| crate::port_ext::decode(&e.to_string()))?;
                raw.extend(rows.into_iter().filter_map(|(id, path)| Some((id, path?))));
            }
            raw.sort();
            raw.dedup_by(|a, b| a.0 == b.0);
            raw.truncate(limit);
            let Some((last, _)) = raw.last().cloned() else { break };
            let ids: Vec<&String> = raw.iter().map(|(id, _)| id).collect();
            let hashed: Vec<String> = read_at(port,
                "SELECT VALUE item_id FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE hash != NONE AND hash != NULL;",
                json!({"ids": ids}), 0)?;
            let full = raw.len() == limit;
            out.extend(raw.into_iter().filter(|(id, _)| !hashed.contains(id)));
            if out.len() >= limit || !full {
                break;
            }
            cursor = last;
        }
        out.truncate(limit);
        Ok(out)
    }
}

pub(crate) fn isolated_root(host: &Host) -> Option<PathBuf> {
    host.profile.isolated().then(|| host.paths.base_dir.canonicalize().unwrap_or_else(|_| host.paths.base_dir.clone()))
}

/// Runs `work` with the restore crate's environment for this host.
pub(crate) fn with_env<R>(host: &Host, work: impl FnOnce(&Env) -> R) -> R {
    with_env_after(host, &|_| {}, work)
}

fn with_env_after<R>(host: &Host, after_run: &dyn Fn(&[String]), work: impl FnOnce(&Env) -> R) -> R {
    let (saver, registrar, pictures) = (HostSaver(host), HostRegistrar(host), HostPictures(host));
    let env = Env {
        port: host.port(), saver: &saver, registrar: &registrar, pictures: &pictures, isolated_root: isolated_root(host),
        data_root: Some(data_root(&host.paths)), now_ms: &now_ms, after_run,
    };
    work(&env)
}

/// After a restore that wrote anything, once the restore run has ended: a `book_sync` run of the
/// restored subjects when there are any (one exclusive run at a time; VV-0361-TD-027), then (WP-0363,
/// R1) every active event computed again. Answers the book sync's run id (None without subjects).
fn sync_after(host: &Host, restore_run: String, subject_ids: Vec<String>) -> Option<String> {
    let (arc, sync_run) = (host.arc()?, (!subject_ids.is_empty()).then(new_uuid));
    let id = sync_run.clone();
    std::thread::Builder::new().name("vv-sourcebook-restore-sync".into()).spawn(move || {
        while arc.runs.status(Some(&restore_run)).is_ok_and(|r| r["state"] == "running") && !arc.closing.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Some(id) = id {
            let _ = crate::subjects::start_sync(&arc, id, subject_ids, None, "restore", true, false);
        }
        crate::walks::wanted_all(&arc);
    }).ok()?;
    sync_run
}

/// This profile's own primary and mirror: never a restore source.
fn own_folders(host: &Host) -> Vec<PathBuf> {
    match host.journal() {
        Some(journal) => vec![journal.config().primary_dir.clone(), journal.config().mirror_dir.clone()],
        None => {
            let primary = data_root(&host.paths).join(PRIMARY_FOLDER);
            vec![mirror_for(&host.paths, &primary), primary]
        }
    }
}

fn parse_input(input: &Value) -> Result<RestoreInput, SbError> {
    serde_json::from_value(input.clone()).map_err(|e| SbError::invalid_input(format!(
        "Send source_dir (the safety copy folder), and optionally pictures_dir, path_prefixes [{{from, to}}] and allow_partial ({e}).",
    )))
}

pub(crate) fn saves_on(host: &Host) -> Result<(), SbError> {
    match host.saves.get() {
        (true, _) => Ok(()),
        (false, reason) => Err(SbError::new(ErrorCode::JournalUnavailable,
            reason.unwrap_or_else(|| "Sourcebook saves are off; check the safety copy in Options.".into()))),
    }
}

/// `sourcebook.restore.preview` (`dry_run`) and `sourcebook.restore.run`.
pub(crate) fn restore(host: &Host, input: &Value, operation: Option<&OperationId>, dry_run: bool) -> Result<Value, SbError> {
    let parsed = parse_input(input)?;
    validate_input(&parsed, isolated_root(host).as_deref(), &own_folders(host))?;
    if !dry_run {
        saves_on(host)?;
    }
    let run_id = operation.map_or_else(new_uuid, |op| op.as_str().to_owned());
    let kind = if dry_run { "restore_preview" } else { "restore" };
    runs::start(host, run_id.clone(), kind, canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
        let restored = std::sync::Mutex::new(Vec::new());
        let note = |ids: &[String]| restored.lock().map_or((), |mut r| r.extend_from_slice(ids));
        let result = with_env_after(host, &note, |env| run_restore(env, &parsed, dry_run, &|p| ctx.progress(voxvulgi_sourcebook::bulk::Progress { phase: p.phase, done: p.done, total: p.total }), &ctx.cancel));
        let restored = restored.into_inner().unwrap_or_default();
        // Whether the restore wrote anything, from its report (a failed restore may have written some).
        let wrote = result.as_ref().map_or(true, |r| r.per_kind.values().any(|k| k.restored > 0) || r.calendar.events.written > 0);
        let sync = (!dry_run && (wrote || !restored.is_empty())).then(|| sync_after(host, run_id, restored)).flatten();
        match result {
            Ok(report) => Ok(Finished { counts: report.trace_counts(), report: { let mut r = json!(report); r["book_sync_run_id"] = json!(sync); r } }),
            Err(error) => {
                let report = damage_report(&parsed, isolated_root(host).as_deref()).map_or(Value::Null, |r| json!(r));
                Err((error, report))
            }
        }
    })
}

fn trace_removed(host: &Host, mode: &str, report: &voxvulgi_restore::RemovedReport) {
    host.emit("sourcebook_removed_check", json!({
        "mode": mode, "checked": report.checked, "marked_removed": report.marked_removed,
        "marked_present": report.marked_present, "elapsed_ms": report.elapsed_ms,
    }), "info");
}

fn trace_hash(host: &Host, report: &voxvulgi_restore::HashReport) {
    host.emit("sourcebook_pictures_hash", json!({
        "hashed": report.hashed, "bytes": report.bytes, "mb_per_s": report.mb_per_s,
        "skipped_large": report.skipped_large, "unreadable": report.unreadable,
    }), "info");
}

/// The daily removal check (the upkeep thread and `sourcebook.removed.check`).
pub(crate) fn removed_daily(host: &Host, cancel: &CancelFlag) -> Result<voxvulgi_restore::RemovedReport, SbError> {
    let report = with_env(host, |env| run_removed_check(env, RemovedMode::daily(), cancel))?;
    trace_removed(host, "daily", &report);
    Ok(report)
}

/// A picture-hashing run (the upkeep thread and `sourcebook.pictures.hash`).
pub(crate) fn hash_pictures(host: &Host, limits: HashLimits, progress: &dyn Fn(voxvulgi_restore::Progress), cancel: &CancelFlag) -> Result<voxvulgi_restore::HashReport, SbError> {
    let report = with_env(host, |env| run_picture_hashing(env, limits, progress, cancel))?;
    trace_hash(host, &report);
    Ok(report)
}

/// The shutdown window of the removal check (at most 500 ms).
pub(crate) fn removed_shutdown(host: &Host) -> Result<voxvulgi_restore::RemovedReport, SbError> {
    let mode = RemovedMode::Shutdown { since_ms: host.started_ms, max_ms: voxvulgi_restore::SHUTDOWN_MAX_MS };
    let report = with_env(host, |env| run_removed_check(env, mode, &CancelFlag::new()))?;
    trace_removed(host, "shutdown", &report);
    Ok(report)
}

fn upkeep_allowed(host: &Host) -> Result<(), SbError> {
    saves_on(host)?;
    if host.runs.restore_running() {
        return Err(SbError::new(ErrorCode::Busy, "A restore is running; upkeep waits until it ends.").with_retry_after(1_000));
    }
    Ok(())
}

/// `sourcebook.removed.check {}`.
pub(crate) fn removed_check(host: &Host, operation: &OperationId) -> Result<Value, SbError> {
    upkeep_allowed(host)?;
    runs::start(host, operation.as_str().to_owned(), "removed_check", canonical_sha256(&json!({"command": "removed"})), |host: &Host, ctx: &RunCtx| {
        ctx.progress(voxvulgi_sourcebook::bulk::Progress { phase: "check", done: 0, total: 0 });
        match removed_daily(host, &ctx.cancel) {
            Ok(report) => Ok(Finished { counts: json!(report), report: json!(report) }),
            Err(error) => Err((error, Value::Null)),
        }
    })
}

/// `sourcebook.pictures.hash {max_files}` (1 to 20,000, default 2,000).
pub(crate) fn pictures_hash(host: &Host, input: &Value, operation: &OperationId) -> Result<Value, SbError> {
    let max_files = match input.get("max_files") {
        None | Some(Value::Null) => voxvulgi_restore::hashing::DAILY_MAX_FILES,
        Some(value) => value.as_u64().filter(|n| (1..=20_000).contains(n))
            .ok_or_else(|| SbError::invalid_input("Send max_files from 1 to 20000."))? as usize,
    };
    upkeep_allowed(host)?;
    let limits = HashLimits { max_files, ..HashLimits::daily() };
    runs::start(host, operation.as_str().to_owned(), "pictures_hash", canonical_sha256(input), move |host: &Host, ctx: &RunCtx| {
        match hash_pictures(host, limits, &|p| ctx.progress(voxvulgi_sourcebook::bulk::Progress { phase: p.phase, done: p.done, total: p.total }), &ctx.cancel) {
            Ok(report) => Ok(Finished { counts: json!(report), report: json!(report) }),
            Err(error) => Err((error, Value::Null)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0364_pictures_sql_follows_the_kind_index() {
        let sql = pictures_sql();
        assert_eq!(sql.lines().count(), IMAGE_EXTENSIONS.len());
        assert!(sql.lines().all(|l| l.contains("file_status = 'available'") && l.contains(KIND_EXPR) && l.contains("LIMIT $limit")));
        assert_eq!(actor_for("sourcebook.restore.run"), "restore");
        assert_eq!(actor_for("sourcebook.pictures.hash"), "voxvulgi");
    }
}
