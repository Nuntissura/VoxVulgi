//! WP-0362 host side of `voxvulgi_calendar` (VV-0362-TD-045): `CalendarHost` over the save
//! sequence, the data root, the trace, identities, titles and the run table, with the request gate
//! (Safe Mode, profile, window); the gallery's event, day and place filter; and the subject's
//! placement sync after a book sync. The calendar applies the gate; the host only actions_enabled.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::{json, Value};
use voxvulgi_adopt::AdoptHost;
use voxvulgi_annotations::{ItemIdentity, PlanOutcome};
use voxvulgi_calendar::reads::{filter_items, filter_label, EventFilter};
use voxvulgi_calendar::{CalendarHost, Gate, Progress, RunCtx, RunWork, SaveResult};
use voxvulgi_kernel::{now_ms, CancelFlag, SbError, StorePort};
use voxvulgi_sourcebook::gallery_plans::{Filters, Listed};

use crate::runs::{self, Finished};
use crate::{new_uuid, CommandRequest, Host, ProfileKind, Surface};

/// The host, the actor its saves are attributed to, and whether the request came from the window.
pub(crate) struct HostCalendar<'a> {
    host: &'a Host,
    actor: String,
    verified: bool,
    from_window: bool,
}

impl CalendarHost for HostCalendar<'_> {
    fn port(&self) -> &dyn StorePort { self.host.port() }
    fn save(&self, command: &str, op: &str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        crate::adopt::HostAdopt(self.host, self.actor.clone()).save(command, op, items, cancel, plan)
    }
    fn trace(&self, row: Value) { self.host.emit("sourcebook_calendar", row, "info") }
    fn data_root(&self) -> PathBuf { crate::journal_service::data_root(&self.host.paths) }
    fn app_data(&self) -> PathBuf { self.host.paths.base_dir.clone() }
    fn new_ids(&self, n: usize) -> Vec<String> { (0..n).map(|_| new_uuid()).collect() }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        let mut found = crate::items::identities(self.host, ids)?;
        Ok(ids.iter().filter_map(|id| found.remove(id).map(|(identity, _)| identity)).collect())
    }
    fn titles(&self, ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError> { crate::subjects::titles(self.host, ids) }
    /// The run's work gets the same actor; progress lands in the run table (as adopt.rs).
    fn start_run(&self, kind: &'static str, run_id: String, input_hash: String, work: RunWork) -> Result<Value, SbError> {
        let (actor, verified) = (self.actor.clone(), self.verified);
        runs::start(self.host, run_id, kind, input_hash, move |host: &Host, ctx: &runs::RunCtx| {
            let progress = |p: &Progress| ctx.table.update(&ctx.run_id, |r| { r.phase = p.phase; r.progress = json!(p); });
            let run = RunCtx { run_id: ctx.run_id.clone(), cancel: ctx.cancel.clone(), progress: &progress };
            work(&HostCalendar { host, actor, verified, from_window: false }, &run).map(|(report, counts)| Finished { report, counts })
        })
    }
    /// Safe Mode is a host without the queue (as the bring-in's start gate).
    fn gate(&self) -> Gate {
        Gate {
            safe_mode: !self.host.queue_runs.load(Ordering::SeqCst), installed: self.host.profile != ProfileKind::Headless,
            from_window: self.from_window, actor: self.actor.clone(), actor_verified: self.verified, now_ms: now_ms(),
        }
    }
    /// WP-0363: a save wrote events or their subject links (compute), or a placement sync started (measure).
    fn depth_changed(&self, subjects: &[String], events: &[String], measure: bool) {
        let (measured, computed) = if measure { (subjects, &[][..]) } else { (&[][..], subjects) };
        crate::walks::wanted(self.host, measured, computed, events);
    }
}

/// `sourcebook.calendar.*` (the registry checked the name, size and operation id). A subject's first
/// page (no cursor) starts its open-sync, as a book open does (VV-0362-TD-029, lead decision mt05-points).
pub(crate) fn dispatch(host: &Host, request: &CommandRequest, input: &Value, actor: &str) -> Result<Value, SbError> {
    let calendar = HostCalendar { host, actor: actor.to_owned(), verified: request.actor_verified, from_window: request.surface == Surface::Window };
    let mut answer = voxvulgi_calendar_io::dispatch(&calendar, &request.command, input, request.operation_id.as_deref(), &request.cancel)?;
    if let (Some(subject), true) = (input["subject_id"].as_str(), request.command == "sourcebook.calendar.page" && input["cursor"].is_null()) {
        follow(host, &[subject.to_owned()], "voxvulgi", true, true);
    }
    // WP-0363: a first page measures its subject (or Everyone) and every page names the colour run.
    if request.command == "sourcebook.calendar.page" {
        if input["cursor"].is_null() {
            crate::walks::opened(host, input["subject_id"].as_str());
        }
        answer["depth_run_id"] = json!(voxvulgi_walks::pending_run());
    }
    Ok(answer)
}

/// After a book sync: each subject's placement sync (`throttle` on a book open). One runs at a time
/// in the process; a busy refusal is not retried (the next open syncs; lead decision mt03-points).
pub(crate) fn follow(host: &Host, subject_ids: &[String], actor: &str, verified: bool, throttle: bool) {
    if host.closing.load(Ordering::SeqCst) || !host.queue_runs.load(Ordering::SeqCst) {
        return;
    }
    let calendar = HostCalendar { host, actor: actor.to_owned(), verified, from_window: false };
    subject_ids.iter().for_each(|subject| { let _ = voxvulgi_calendar::placement::start_sync(&calendar, subject, throttle); });
}

fn event_filter(filters: &Filters) -> EventFilter {
    EventFilter { event_id: filters.event_id.clone(), from_day: filters.from_day, to_day: filters.to_day, place: filters.place.clone() }
}

/// The gallery's event, day and place filter as its list filter (plan `event_items`), intersected
/// with a source filter's list when both are set (lead decision mt03-points).
pub(crate) fn resolve(port: &dyn StorePort, filters: &mut Filters) -> Result<(), SbError> {
    let filter = event_filter(filters);
    let Some(mut ids) = (if filter.is_empty() { None } else { filter_items(port, &filter)? }) else { return Ok(()) };
    if let Some(source) = filters.listed.as_ref() {
        let keep: HashSet<&String> = source.ids.iter().collect();
        ids.retain(|id| keep.contains(id));
    }
    filters.listed = Some(Arc::new(Listed { plan: "event_items", ids }));
    Ok(())
}

/// The gallery answer's `filter_label`: the event's name, or "(no longer listed)".
pub(crate) fn label(port: &dyn StorePort, filters: &Filters) -> Result<Option<String>, SbError> {
    if filters.event_id.is_none() {
        return Ok(None);
    }
    filter_label(port, &event_filter(filters))
}
