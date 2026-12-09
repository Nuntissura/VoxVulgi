//! WP-0363 host side of `voxvulgi_walks` (VV-0363-TD-001 onward): `WalksHost` over the save
//! sequence, the trace, the request gate and the run table, and the engine's read-only readers
//! (the four subscription lists, the newest index receipt, the removals from downloads); the four
//! `sourcebook.depth.*` commands and the colour run's triggers. No archiver row is written here.

use std::sync::atomic::Ordering;

use serde_json::{json, Value};
use voxvulgi_adopt::AdoptHost;
use voxvulgi_annotations::PlanOutcome;
use voxvulgi_kernel::{now_ms, CancelFlag, SbError, StorePort};
use voxvulgi_walks::{Gate, IndexReceipt, Progress, RefreshEvidence, Request, RunCtx, RunWork, SaveResult, WalksHost};

use crate::port_ext::{engine_error, read_at};
use crate::runs::{self, Finished};
use crate::{new_uuid, CommandRequest, Host, ProfileKind};

/// The host and the actor its saves are attributed to.
pub(crate) struct HostWalks<'a> {
    host: &'a Host,
    actor: String,
    verified: bool,
}

/// A time of 0 or less is no time.
fn real(ms: Option<i64>) -> Option<i64> {
    ms.filter(|ms| *ms > 0)
}

impl WalksHost for HostWalks<'_> {
    fn port(&self) -> &dyn StorePort { self.host.port() }
    fn save(&self, command: &str, op: &str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        crate::adopt::HostAdopt(self.host, self.actor.clone()).save(command, op, items, cancel, plan)
    }
    fn trace(&self, row: Value) { self.host.emit("sourcebook_colours", row, "info") }
    fn new_ids(&self, n: usize) -> Vec<String> { (0..n).map(|_| new_uuid()).collect() }
    /// Safe Mode is a host without the queue (as calendar.rs builds it).
    fn gate(&self) -> Gate {
        Gate {
            safe_mode: !self.host.queue_runs.load(Ordering::SeqCst), installed: self.host.profile != ProfileKind::Headless,
            from_window: false, actor: self.actor.clone(), actor_verified: self.verified, now_ms: now_ms(),
        }
    }
    fn saves_on(&self) -> bool { crate::restore_host::saves_on(self.host).is_ok() && !self.host.closing.load(Ordering::SeqCst) }
    /// interface.walks.evidence: the four engine readers, mapped field by field.
    fn evidence(&self) -> Result<Vec<RefreshEvidence>, SbError> {
        let (store, paths) = (&self.host.store, &self.host.paths);
        let e = |service: &str, subscription_id: String, source_url: String, canonical_profile_id: Option<String>, active: bool, success: Option<i64>, error: Option<i64>| RefreshEvidence {
            service: service.into(), subscription_id, source_url, canonical_profile_id, active, success_ms: real(success), error_ms: real(error),
            page_limit: None, include_posts: true, include_reels: true, row_updated_ms: None,
        };
        let mut out: Vec<RefreshEvidence> = store.desktop_youtube_subscriptions(paths).map_err(engine_error)?.into_iter()
            .map(|s| e("youtube", s.id, s.source_url, None, s.active, s.last_checked_at_ms, s.last_error_at_ms)).collect();
        out.extend(store.desktop_instagram_subscriptions(paths).map_err(engine_error)?.into_iter().map(|s| RefreshEvidence {
            include_posts: s.include_posts, include_reels: s.include_reels, row_updated_ms: real(Some(s.updated_at_ms)),
            ..e("instagram", s.id, s.source_url, s.canonical_profile_id, s.active, s.last_success_at_ms, s.last_error_at_ms)
        }));
        out.extend(store.desktop_tiktok_subscriptions().map_err(engine_error)?.into_iter()
            .map(|s| e("tiktok", s.id, s.source_url, s.canonical_profile_id, s.active, s.last_success_at_ms, s.last_error_at_ms)));
        out.extend(store.desktop_image_subscriptions().map_err(engine_error)?.into_iter().map(|s| RefreshEvidence {
            page_limit: Some(s.max_pages as u64), ..e("image", s.id, s.source_url, None, s.active, s.last_success_at_ms, s.last_error_at_ms)
        }));
        Ok(out)
    }
    fn receipt(&self, subscription_id: &str) -> Result<Option<IndexReceipt>, SbError> {
        let found = self.host.store.desktop_latest_subscription_index_status(&self.host.paths, subscription_id).map_err(engine_error)?;
        Ok(found.map(|r| IndexReceipt {
            job_id: r.job_id, started_at_ms: r.started_at_ms, updated_at_ms: r.updated_at_ms, phase: r.phase, source_complete: r.source_complete,
            requested_limit: r.requested_limit.map(|n| n as u64), effective_limit: r.effective_limit.map(|n| n as u64), canary_only: r.canary_only,
            discovered: r.discovered as u64, held: r.held as u64,
        }))
    }
    /// Active removals from downloads (restored_at_ms null), REMOVAL_PAGE a page, at most MAX_REMOVAL_PAGES.
    fn removed(&self, service: &str, subscription_id: &str) -> Result<Vec<String>, SbError> {
        let mut out = Vec::new();
        if service == "image" {
            return Ok(out);
        }
        for page in 0..voxvulgi_walks::MAX_REMOVAL_PAGES {
            let size = voxvulgi_walks::REMOVAL_PAGE;
            let found = self.host.store.desktop_playlist_exclusion_page(service, subscription_id, "", true, (page * size) as u32, size as u32).map_err(engine_error)?;
            let full = found.items.len() >= size;
            out.extend(found.items.into_iter().filter(|i| i.restored_at_ms.is_none()).map(|i| i.media_id));
            if !full {
                break;
            }
        }
        Ok(out)
    }
    /// The run's work gets the same actor; progress lands in the run table (as calendar.rs).
    fn start_run(&self, kind: &'static str, run_id: String, input_hash: String, work: RunWork) -> Result<Value, SbError> {
        let (actor, verified) = (self.actor.clone(), self.verified);
        runs::start(self.host, run_id, kind, input_hash, move |host: &Host, ctx: &runs::RunCtx| {
            let progress = |p: &Progress| ctx.table.update(&ctx.run_id, |r| { r.phase = p.phase; r.progress = json!(p); });
            let run = RunCtx { run_id: ctx.run_id.clone(), cancel: ctx.cancel.clone(), progress: &progress };
            work(&HostWalks { host, actor, verified }, &run).map(|(report, counts)| Finished { report, counts })
        })
    }
}

/// `sourcebook.depth.*` (the registry checked the name, size and operation id); the check also
/// needs Sourcebook saves on (the existing saves-off sentence).
pub(crate) fn dispatch(host: &Host, request: &CommandRequest, input: &Value, actor: &str) -> Result<Value, SbError> {
    if request.command == voxvulgi_walks::COMMAND && host.queue_runs.load(Ordering::SeqCst) {
        crate::restore_host::saves_on(host)?;
    }
    let walks = HostWalks { host, actor: actor.to_owned(), verified: request.actor_verified };
    voxvulgi_walks::dispatch(&walks, &request.command, input, request.operation_id.as_deref(), &request.cancel)
}

/// `sourcebook.status` and `sourcebook.lookup` (WP-0366): read only, on every profile.
pub(crate) fn agent_dispatch(host: &Host, request: &CommandRequest, input: &Value) -> Result<Value, SbError> {
    let walks = HostWalks { host, actor: request.actor.clone(), verified: request.actor_verified };
    voxvulgi_walks::agent::dispatch(&walks, &request.command, input)
}

fn ask(host: &Host, request: Request) -> Option<String> {
    voxvulgi_walks::request(&HostWalks { host, actor: "voxvulgi".into(), verified: true }, request)
}

/// A colour run for these subjects (measured or computed) and events (decision colour-run).
pub(crate) fn wanted(host: &Host, measure: &[String], compute: &[String], events: &[String]) -> Option<String> {
    if measure.is_empty() && compute.is_empty() && events.is_empty() {
        return voxvulgi_walks::pending_run();
    }
    ask(host, Request { measure: measure.to_vec(), compute: compute.to_vec(), events: events.to_vec(), ..Request::default() })
}

/// Every active event computed again (after a restore that wrote anything).
pub(crate) fn wanted_all(host: &Host) -> Option<String> {
    ask(host, Request { all_events: true, ..Request::default() })
}

/// A calendar's first page: the subject measured (throttled by its id), or with Everyone every
/// active subject that has a linked source (at most MAX_RUN_SUBJECTS) and a sweep (EVERYONE_KEY).
pub(crate) fn opened(host: &Host, subject_id: Option<&str>) -> Option<String> {
    let Some(subject) = subject_id else {
        let active = voxvulgi_subjects::sync::active_subject_ids(host.port()).ok()?;
        let pairs: Vec<(String, String)> = read_at(host.port(), voxvulgi_subjects::reads::LINKED_LINKS_SQL, json!({}), 0).ok()?;
        let measure: Vec<String> = active.into_iter().filter(|s| pairs.iter().any(|(id, _)| id == s)).take(voxvulgi_walks::MAX_RUN_SUBJECTS).collect();
        return ask(host, Request { measure, sweep: true, throttle: Some(voxvulgi_walks::EVERYONE_KEY.into()), ..Request::default() });
    };
    ask(host, Request { measure: vec![subject.to_owned()], throttle: Some(subject.to_owned()), ..Request::default() })
}
