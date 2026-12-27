//! The calendar command table and dispatch (VV-0362-TD-046; interface `commands`): 13 reads and 15
//! writes named `sourcebook.calendar.<name>`. Writes carry an `operation_id`; Safe Mode refuses
//! every write except `notes.set` ("Calendar changes need normal mode."); on the installed profile
//! only the window starts an import. Bulk paths save in chunks through `voxvulgi_calendar`'s
//! [`ChunkWriter`]; runs keep their change lists for `undo` (`plans::keep_changes`). Moved from
//! `voxvulgi_calendar` by decision mt02-split; only the crate path changed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{json, Value};
use voxvulgi_annotations::ItemIdentity;
use voxvulgi_kernel::when::{bounds, day_of, fixed_offset, When};
use voxvulgi_kernel::{CancelFlag, CommandDescriptor, Effect, EntryKind, ErrorCode, SbError};

use voxvulgi_calendar::plans::{changes_of, forget_changes, keep_changes, new_placement, plan_attachment, plan_event_confirm, plan_event_parts, plan_event_state, plan_import_record, plan_live_placements, plan_vault_links, Change, EventPart, PlacementWant};
use voxvulgi_calendar::rows::{attachment_id_of, attachment_rows, attachments_of_event, event_id_of, event_map, events_of_import, list_json, normal_id, placement_key, placement_rows, placements_of_event, EventRow, PlacementRow, VaultLinkRow};
use crate::vault::{folder_refusal, last_read, notes_changed, notes_folder, read_vault, RealVaultFs};
use voxvulgi_calendar::{CalendarHost, RunCtx, CHUNK_ROWS, KINDS, MAX_ATTACHMENTS, MAX_LINK_CHARS, MAX_NAME_CHARS, MAX_OTHER_NAMES, MAX_OTHER_NAME_CHARS, MAX_PLACE_CHARS, MAX_PLACE_IDS, PREVIEW_APPROVABLE_MS};

pub use voxvulgi_calendar::saves::{ChunkWriter, Saved, RUN_ATTACH, RUN_BULK, RUN_IMPORT, RUN_IMPORT_PREVIEW, RUN_IMPORT_RETIRE, RUN_PLACE, RUN_RETIRE, RUN_SYNC, RUN_VAULT};

/// The refusal of a calendar write in Safe Mode.
pub const SAFE_MODE_SENTENCE: &str = "Calendar changes need normal mode.";

const fn d(name: &'static str, effect: Effect, max_input_bytes: usize, summary: &'static str) -> CommandDescriptor {
    CommandDescriptor { name, effect, max_input_bytes, summary }
}

/// The calendar commands; the host's registry serves voxvulgi_sourcebook's, then voxvulgi_adopt's, then these.
pub const DESCRIPTORS: &[CommandDescriptor] = &[
    d("sourcebook.calendar.resolve", Effect::Read, 4096, "Resolve direct, group and undated timeline work: {subject_id, cursor?, limit?}."),
    d("sourcebook.calendar.grid", Effect::Read, 1024, "Month or year grid: {view, focus, selected?, key?, shift?, scope?, subject_id?, cursor?, limit?} with YYYY-MM-DD dates. Subject, combined or unassigned scope adds counts and a page of events."),
    d("sourcebook.calendar.page", Effect::Read, 4 * 1024, "One page of the calendar: {subject_id|null, show_all, today, cursor?, around_day?, limit?}; {rows, next, held_back, imports, notes, plan, elapsed_ms}."),
    d("sourcebook.calendar.strip", Effect::Read, 1024, "The year strip: {subject_id|null, show_all, today}; {years: [{year, months}], more_years}."),
    d("sourcebook.calendar.event.get", Effect::Read, 1024, "One event with its when, old rows and attachments: {event_id, today?}."),
    d("sourcebook.calendar.parse", Effect::Read, 4 * 1024, "Read an add line without saving: {line, today, local_zone, local_offset_min, subject_id|null, dropped_spans}; ParseAnswer."),
    d("sourcebook.calendar.unplaced.days", Effect::Read, 1024, "A subject's book items without an event, by day: {subject_id}; {groups, over_limit}."),
    d("sourcebook.calendar.unplaced.page", Effect::Read, 2 * 1024, "One page of a No event yet day: {subject_id, day, basis, cursor?, limit?}; {rows, next}."),
    d("sourcebook.calendar.nearest", Effect::Read, 8 * 1024, "The nearest events of days: {subject_id|null, days (at most 400)}; {days}."),
    d("sourcebook.calendar.import.preview", Effect::Read, 8 * 1024, "Check an old job's event lists, writing nothing: {job_root, subject_id}; {run_id}; the run's report."),
    d("sourcebook.calendar.attach_batch.preview", Effect::Read, 1024, "What attach from batch would place: {batch_id, subject_id}."),
    d("sourcebook.calendar.notes.status", Effect::Read, 1024, "Your notes folder and what was read from it: {}."),
    d("sourcebook.calendar.attachment.read", Effect::Read, 1024, "Bytes of an attached picture: {attachment_id, offset, length <= 65536}; {data_base64, size, type, eof}."),
    d("sourcebook.calendar.import.start", Effect::Write, 8 * 1024, "Bring in the events of an approved check: {preview_run_id, report_hash, subject_id}; operation_id = run id; the window starts it on the installed app; {run_id, import_id}."),
    d("sourcebook.calendar.import.retire", Effect::Write, 1024, "Remove an import's unconfirmed, unedited events from the calendar, or bring them back: {import_id, active}; {run_id}."),
    d("sourcebook.calendar.event.define", Effect::Write, 16 * 1024, "Add or edit an event: {event_id|null, name, other_names, kind, when, local_offset_min?, zone, venue, city, subject_ids, expected_rev?, career_phase?, evidence_url?, published_on?, timeline_state?}; {event_id, rev, created, sync_run_ids}."),
    d("sourcebook.calendar.event.confirm", Effect::Write, 48 * 1024, "Confirm or unconfirm events: {event_ids (1..500) | import_id + label_basis 'authority', confirmed}; {changed, unchanged, run_id, sync_run_ids}."),
    d("sourcebook.calendar.event.retire", Effect::Write, 1024, "Delete an event or merge it into another: {event_id, into_event_id|null}; {run_id}."),
    d("sourcebook.calendar.placement.set", Effect::Write, 96 * 1024, "Place, confirm, reject or remove placements: {event_id, action, item_ids? | batch_day? | book_day?, confirm_event?}; {changed, unchanged, event_confirmed, run_id}."),
    d("sourcebook.calendar.sync", Effect::Write, 1024, "Check a subject's by-date placements: {subject_id}; {run_id, joined}."),
    d("sourcebook.calendar.attach_batch.start", Effect::Write, 1024, "Place a batch's pictures on confirmed events by their old-list day: {batch_id, subject_id, preview_hash}; {run_id}."),
    d("sourcebook.calendar.notes.set", Effect::Write, 4 * 1024, "Set or clear your notes folder: {folder|null}; the notes status."),
    d("sourcebook.calendar.notes.refresh", Effect::Write, 1024, "Read your notes again when they changed: {force?}; {run_id|null, unchanged}."),
    d("sourcebook.calendar.notes.match", Effect::Write, 2 * 1024, "Match a notes id to a subject: {vault_id, subject_id|null}; {changed, events_updated}."),
    d("sourcebook.calendar.attachment.part", Effect::Write, 127 * 1024, "One part of a pasted picture: {upload_id, index, total, data_base64}; parts of 65,536 to 96,000 bytes (part 0 sets the size); {received_bytes}."),
    d("sourcebook.calendar.attachment.add", Effect::Write, 4 * 1024, "Attach a link or an uploaded picture to an event: {event_id, link? | upload_id + sha256 + size}."),
    d("sourcebook.calendar.attachment.set", Effect::Write, 1024, "Remove an attachment or bring it back: {attachment_id, state}; {changed}."),
    d("sourcebook.calendar.undo", Effect::Write, 1024, "Undo a calendar run: {run_id}; {written, skipped_changed_since}."),
];

fn invalid(message: impl Into<String>) -> SbError {
    SbError::invalid_input(message)
}

fn require_op(operation_id: Option<&str>) -> Result<String, SbError> {
    let op = operation_id.ok_or_else(|| invalid("Send an operation_id (a UUID) with this change."))?;
    Ok(voxvulgi_kernel::OperationId::try_from(op)?.as_str().to_owned())
}

fn str_of<'v>(input: &'v Value, field: &str) -> Option<&'v str> {
    input.get(field).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())
}

fn hex_of(input: &Value, field: &str) -> Result<String, SbError> {
    str_of(input, field).filter(|t| voxvulgi_calendar::is_hex64(t)).map(str::to_owned).ok_or_else(|| invalid(format!("Send {field} as 64 hex characters; reload the calendar.")))
}

fn subject_of(input: &Value) -> Result<Option<String>, SbError> {
    match str_of(input, "subject_id") {
        None => Ok(None),
        Some(s) => {
            voxvulgi_subjects::check_subject_id(s)?;
            Ok(Some(s.to_owned()))
        }
    }
}

fn from_input<T: serde::de::DeserializeOwned>(input: &Value) -> Result<T, SbError> {
    serde_json::from_value(input.clone()).map_err(|e| invalid(format!("The request is not in the expected shape ({e}).")))
}

fn today_of(input: &Value, host: &dyn CalendarHost) -> u32 {
    input.get("today").and_then(Value::as_u64).map(|d| d as u32).filter(|d| voxvulgi_kernel::when::is_real_day(*d)).unwrap_or_else(|| day_of(host.gate().now_ms, voxvulgi_calendar::placement::default_offset()))
}

fn op_hash(input: &Value) -> String {
    voxvulgi_calendar::sha_hex(&voxvulgi_adopt::canonical_json(input))
}

/// Serves one `sourcebook.calendar.*` command.
pub fn dispatch(host: &dyn CalendarHost, command: &str, input: &Value, operation_id: Option<&str>, cancel: &CancelFlag) -> Result<Value, SbError> {
    let descriptor = DESCRIPTORS.iter().find(|d| d.name == command).ok_or_else(|| invalid("Unknown Sourcebook command."))?;
    let name = &command["sourcebook.calendar.".len()..];
    let gate = host.gate();
    if descriptor.effect == Effect::Write && gate.safe_mode && name != "notes.set" {
        return Err(SbError::new(ErrorCode::NotReady, SAFE_MODE_SENTENCE));
    }
    let port = host.port();
    match name {
        "resolve" => crate::timeline::resolve(port, input, gate.now_ms),
        "grid" => {
            let mut answer = crate::grid::render(from_input(input)?)?;
            if input.get("scope").is_some() {
                crate::range::fill(port, input, &mut answer, gate.now_ms)?;
            }
            Ok(answer)
        }
        "page" => {
            let mut answer = voxvulgi_calendar::reads::calendar_page_at(port, &from_input(input)?, gate.now_ms)?;
            answer["notes"] = notes_line(host);
            Ok(answer)
        }
        "strip" => voxvulgi_calendar::reads::strip(port, &from_input(input)?),
        "event.get" => voxvulgi_calendar::reads::event_get_on(port, &hex_of(input, "event_id")?, today_of(input, host), gate.now_ms),
        "parse" => parse(host, input),
        "unplaced.days" => {
            let subject = subject_of(input)?.ok_or_else(|| invalid("Choose a subject (subject_id)."))?;
            let (groups, over) = voxvulgi_calendar::shelf::unplaced_groups(host, &subject)?;
            Ok(json!({"groups": groups, "over_limit": over}))
        }
        "unplaced.page" => voxvulgi_calendar::shelf::unplaced_page(host, &from_input(input)?),
        "nearest" => {
            let days: Vec<u32> = input.get("days").and_then(Value::as_array).map(|d| d.iter().filter_map(Value::as_u64).map(|d| d as u32).collect()).unwrap_or_default();
            if days.len() > 400 {
                return Err(invalid("Ask for at most 400 days at once."));
            }
            let found = voxvulgi_calendar::shelf::nearest(port, subject_of(input)?.as_deref(), &days)?;
            Ok(json!({"days": found.into_iter().map(|(d, v)| (d.to_string(), json!(v))).collect::<serde_json::Map<_, _>>()}))
        }
        "import.preview" => import_preview(host, input),
        "attach_batch.preview" => Ok(json!(voxvulgi_calendar::placement::attach_batch_preview(port, &hex_of(input, "batch_id")?, &subject_of(input)?.ok_or_else(|| invalid("Choose a subject (subject_id)."))?)?)),
        "notes.status" => Ok(notes_status(host)),
        "attachment.read" => attachment_read(host, input),
        "import.start" => import_start(host, input, operation_id),
        "import.retire" => import_retire(host, input, operation_id),
        "event.define" => define(host, input, &require_op(operation_id)?, gate.actor_verified && !gate.from_window),
        "event.confirm" => confirm(host, input, &require_op(operation_id)?),
        "event.retire" => retire(host, input, operation_id),
        "placement.set" => placement_set(host, input, &require_op(operation_id)?, cancel),
        "sync" => {
            let subject = subject_of(input)?.ok_or_else(|| invalid("Choose a subject (subject_id)."))?;
            voxvulgi_calendar::placement::start_sync(host, &subject, false)?.ok_or_else(|| SbError::new(ErrorCode::NotReady, SAFE_MODE_SENTENCE)).inspect(|_| host.depth_changed(std::slice::from_ref(&subject), &[], true))
        }
        "attach_batch.start" => attach_start(host, input, operation_id),
        "notes.set" => notes_set(host, input),
        "notes.refresh" => notes_refresh(host, input, operation_id),
        "notes.match" => notes_match(host, input, &require_op(operation_id)?),
        "attachment.part" => {
            let upload = str_of(input, "upload_id").unwrap_or_default();
            let number = |field: &str| input.get(field).and_then(Value::as_u64).map(|n| u32::try_from(n).unwrap_or(u32::MAX));
            let (Some(index), Some(total)) = (number("index"), number("total")) else {
                voxvulgi_calendar::attach::discard_upload(&host.data_root(), upload);
                return Err(invalid("Send the part's index and the number of parts (total)."));
            };
            let text = input.get("data_base64").and_then(Value::as_str).unwrap_or_default();
            Ok(json!({"received_bytes": voxvulgi_calendar::attach::put_part_base64(&host.data_root(), upload, index, total, text)?}))
        }
        "attachment.add" => attachment_add(host, input, &require_op(operation_id)?),
        "attachment.set" => attachment_set(host, input, &require_op(operation_id)?),
        "undo" => undo(host, &str_of(input, "run_id").ok_or_else(|| invalid("Send the run_id to undo."))?.to_owned()),
        _ => Err(invalid("Unknown Sourcebook command.")),
    }
}

fn parse(host: &dyn CalendarHost, input: &Value) -> Result<Value, SbError> {
    let line = input.get("line").and_then(Value::as_str).unwrap_or_default().to_owned();
    let spans: Vec<(usize, usize)> = input.get("dropped_spans").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|s| Some((s.get(0)?.as_u64()? as usize, s.get(1)?.as_u64()? as usize))).collect();
    let parsed = voxvulgi_calendar::parse::ParseInput {
        line, today: today_of(input, host), local_zone: str_of(input, "local_zone").unwrap_or(voxvulgi_calendar::DEFAULT_ZONE).to_owned(),
        local_offset_min: input.get("local_offset_min").and_then(Value::as_i64).unwrap_or(540) as i32, default_zone: voxvulgi_calendar::DEFAULT_ZONE.to_owned(),
        subject_id: subject_of(input)?, dropped_spans: spans,
    };
    let subjects = voxvulgi_calendar::rows::active_subject_names(host.port())?;
    Ok(json!(voxvulgi_calendar::parse::parse_line(&parsed, &subjects)))
}

fn import_preview(host: &dyn CalendarHost, input: &Value) -> Result<Value, SbError> {
    let job_root = str_of(input, "job_root").ok_or_else(|| invalid("Choose the old job's folder (job_root)."))?;
    let prepared = crate::import::ImportInput { job_root: job_root.into(), subject_id: subject_of(input)?, app_data: host.app_data(), data_root: host.data_root() };
    crate::import::resolve_task(&voxvulgi_adopt::RealFs, &prepared.job_root, &prepared.app_data, &prepared.data_root)?;
    let run_id = host.new_ids(1).remove(0);
    let work: voxvulgi_calendar::RunWork = Box::new(move |host: &dyn CalendarHost, ctx: &RunCtx| {
        let mut progress = |p: voxvulgi_calendar::Progress| (ctx.progress)(&p);
        let (report, mut plan) = crate::import::import_preview(&voxvulgi_adopt::RealFs, host.port(), &prepared, &ctx.cancel, &mut progress).map_err(|e| (e, Value::Null))?;
        plan.finished_at_ms = host.gate().now_ms;
        host.trace(json!({"run_id": ctx.run_id, "kind": RUN_IMPORT_PREVIEW, "phase": "preview", "rows": report.registry["rows"], "elapsed_ms": report.elapsed_ms}));
        crate::import::keep_plan(&ctx.run_id, plan);
        let counts = json!({"rows": report.registry["rows"], "elapsed_ms": report.elapsed_ms});
        Ok((json!({"report": report}), counts))
    });
    host.start_run(RUN_IMPORT_PREVIEW, run_id, op_hash(input), work)
}

fn import_start(host: &dyn CalendarHost, input: &Value, operation_id: Option<&str>) -> Result<Value, SbError> {
    let gate = host.gate();
    if gate.installed && !gate.from_window {
        return Err(SbError::new(ErrorCode::NotPermitted, "The operator starts an import from the window."));
    }
    let op = require_op(operation_id)?;
    let preview = str_of(input, "preview_run_id").ok_or_else(|| invalid("Send the preview_run_id of the check."))?;
    let hash = str_of(input, "report_hash").unwrap_or_default();
    let plan = crate::import::kept_plan(preview).ok_or_else(|| invalid("This check is no longer kept; check again."))?;
    if !(0..=PREVIEW_APPROVABLE_MS).contains(&(gate.now_ms - plan.finished_at_ms)) {
        return Err(invalid("This check is older than 60 minutes; check again."));
    }
    if plan.report_hash != hash {
        return Err(invalid("The report changed since it was shown; check again."));
    }
    let subject = subject_of(input)?;
    if subject != plan.subject_id {
        return Err(invalid("The subject differs from the check; check again."));
    }
    if crate::import::list_hashes(&voxvulgi_adopt::RealFs, &plan.task_dir)? != plan.files.iter().map(|f| f.sha256.clone()).collect::<Vec<_>>() {
        return Err(invalid("The event list changed since the check; check again."));
    }
    let import_id = voxvulgi_calendar::rows::import_id_of(&plan.task_id);
    let start = crate::import::ImportStart { preview_run_id: preview.to_owned(), report_hash: hash.to_owned(), subject_id: subject, run_id: op.clone(), actor: gate.actor.clone(), actor_verified: gate.actor_verified };
    let work: voxvulgi_calendar::RunWork = Box::new(move |host: &dyn CalendarHost, ctx: &RunCtx| {
        let result = crate::import::import_run(host, &voxvulgi_adopt::RealFs, &plan, &start, ctx, &ctx.cancel).map_err(|e| (e, Value::Null))?;
        let value = json!(result);
        Ok((value.clone(), value))
    });
    let mut answer = host.start_run(RUN_IMPORT, op, op_hash(input), work)?;
    answer["import_id"] = json!(import_id);
    Ok(answer)
}

/// Runs `work` as a write run under the operation id (a fresh id without one).
fn run(host: &dyn CalendarHost, kind: &'static str, operation_id: Option<&str>, input: &Value, work: impl FnOnce(&dyn CalendarHost, &RunCtx) -> Result<Value, SbError> + Send + 'static) -> Result<Value, SbError> {
    let run_id = match operation_id {
        Some(op) => require_op(Some(op))?,
        None => host.new_ids(1).remove(0),
    };
    let boxed: voxvulgi_calendar::RunWork = Box::new(move |host: &dyn CalendarHost, ctx: &RunCtx| {
        let value = work(host, ctx).map_err(|e| (e, Value::Null))?;
        Ok((value.clone(), value))
    });
    host.start_run(kind, run_id, op_hash(input), boxed)
}

/// The wanted rows of events changing state or confirmation in chunks, their by-date placements
/// withdrawn when an event leaves the placeable set (deleted, merged or unconfirmed); keeps changes.
fn write_events(writer: &mut ChunkWriter, host: &dyn CalendarHost, wanted: &[EventRow], part: EventPart, changes: &mut Vec<Change>) -> Result<(u64, u64), SbError> {
    let (mut changed, mut unchanged) = (0, 0);
    for chunk in wanted.chunks(CHUNK_ROWS) {
        let before = event_map(host.port(), &chunk.iter().map(|e| e.event_id.clone()).collect::<Vec<_>>())?;
        let leaving: Vec<&EventRow> = chunk.iter().filter(|w| !(w.is_active() && w.is_confirmed())).collect();
        let mut withdraw: Vec<PlacementRow> = Vec::new();
        for e in &leaving {
            withdraw.extend(placements_of_event(host.port(), &e.event_id)?.into_iter().filter(|p| p.state == "by_date").map(|p| PlacementRow { state: "withdrawn".into(), ..p }));
        }
        let ids: Vec<String> = withdraw.iter().map(|p| p.item_id.clone()).collect();
        let identities: HashMap<String, ItemIdentity> = host.identities(&ids)?.into_iter().map(|i| (normal_id(&i.item_id), i)).collect();
        let wants: Vec<PlacementWant> = withdraw.iter().filter_map(|p| Some(PlacementWant { row: p.clone(), identity: identities.get(&p.item_id)?.clone() })).collect();
        let saved = writer.save(chunk.len() + wants.len(), &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| {
            let events = match part {
                EventPart::Confirm => plan_event_confirm(port, chunk, ctx)?,
                EventPart::State => plan_event_state(port, chunk, ctx)?,
                EventPart::Def => plan_event_parts(port, chunk, &[EventPart::Def], "operator", ctx)?,
            };
            Ok(vec![events, plan_live_placements(port, &wants, ctx)?])
        })?;
        for w in chunk {
            match before.get(&w.event_id) {
                Some(b) if saved.applied && (b.confirm_after() != w.confirm_after() || b.state_after() != w.state_after() || b.def_after() != w.def_after()) => {
                    changed += 1;
                    changes.push(Change::Event { part, before: b.clone(), after: w.clone() });
                }
                _ => unchanged += 1,
            }
        }
        if saved.applied {
            changes.extend(wants.into_iter().map(|w| Change::Placement { before: Some(PlacementRow { state: "by_date".into(), ..w.row.clone() }), after: w.row, identity: w.identity }));
        }
    }
    Ok((changed, unchanged))
}

/// Starts placement syncs of the subjects (errors and Safe Mode skipped); their run ids.
fn sync_subjects(host: &dyn CalendarHost, subjects: impl IntoIterator<Item = String>) -> Vec<String> {
    subjects.into_iter().collect::<BTreeSet<_>>().into_iter()
        .filter_map(|s| voxvulgi_calendar::placement::start_sync(host, &s, false).ok().flatten()?["run_id"].as_str().map(str::to_owned)).collect()
}

fn text_list(input: &Value, field: &str) -> Vec<String> {
    input.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect()
}

fn place_text(input: &Value, field: &str) -> Result<Option<String>, SbError> {
    match str_of(input, field) {
        Some(t) if t.chars().count() > MAX_PLACE_CHARS => Err(invalid(format!("The {field} is longer than {MAX_PLACE_CHARS} characters; shorten it."))),
        other => Ok(other.map(str::to_owned)),
    }
}

/// The event's start instant and offset (WP-0362 D9): the value's own offset, the zone's fixed
/// offset, or the window's `local_offset_min` only for the operator's own time (a zone named and not
/// in the fixed table, equal to `local_zone` when the window sends it); zone null keeps the offset
/// null (the default zone is assumed).
fn timing(start: &When, zone: Option<&str>, input: &Value, day: u32) -> (Option<i64>, Option<i32>) {
    let local = input.get("local_offset_min").and_then(Value::as_i64).filter(|o| (-840..=840).contains(o)).map(|o| o as i32);
    let own = zone.is_some_and(|z| str_of(input, "local_zone").is_none_or(|l| l == z));
    voxvulgi_calendar::plans::event_timing(start, zone.and_then(fixed_offset).or(local.filter(|_| own)), day)
}

fn timeline_fields(row: &mut EventRow, input: &Value, new: bool, seat: bool, now_ms: i64) -> Result<(), SbError> {
    for key in ["career_phase", "evidence_url", "published_on", "timeline_state"] {
        if !input[key].is_null() && str_of(input, key).is_none() {
            return Err(invalid(format!("Send {key} as non-empty text.")));
        }
    }
    if let Some(phase) = str_of(input, "career_phase") {
        if phase.chars().count() > 80 || phase.chars().any(char::is_control) {
            return Err(invalid("Use up to 80 characters on one line for career_phase."));
        }
        row.career_phase = Some(phase.to_owned());
    }
    if let Some(url) = str_of(input, "evidence_url") {
        if voxvulgi_subjects::site_key(url).is_none() {
            return Err(invalid("Use a public HTTP or HTTPS evidence URL without credentials."));
        }
        row.evidence_url = Some(check_link(url)?);
    }
    if let Some(date) = str_of(input, "published_on") {
        let day = date.replace('-', "").parse::<u32>().ok();
        if date.len() != 10 || date.get(4..5) != Some("-") || date.get(7..8) != Some("-")
            || date.bytes().filter(u8::is_ascii_digit).count() != 8 || !day.is_some_and(voxvulgi_kernel::when::is_real_day) {
            return Err(invalid("Use a real publication date in YYYY-MM-DD format."));
        }
        row.published_on = Some(date.to_owned());
    }
    let future = row.is_future(now_ms);
    let state = str_of(input, "timeline_state");
    if !new {
        if state.is_some() && state != row.effective_timeline_state() {
            return Err(invalid("Use the event confirmation action to change its status."));
        }
        if future && row.is_confirmed() {
            return Err(invalid("Unconfirm this event before moving it into the future."));
        }
        return Ok(());
    }
    let metadata = row.career_phase.is_some() || row.evidence_url.is_some() || row.published_on.is_some();
    let state = state.or_else(|| if future { Some("planned") } else { metadata.then_some("proposed") });
    match state {
        Some("verified") if future => return Err(invalid("A future event cannot be verified.")),
        Some("verified") if seat && row.evidence_url.is_none() => return Err(invalid("Include evidence_url for a verified event.")),
        Some("planned" | "proposed") => row.confirm_state = "unconfirmed".into(),
        Some("verified") | None => {}
        _ => return Err(invalid("Use planned, proposed or verified for timeline_state.")),
    }
    row.timeline_state = state.map(str::to_owned);
    Ok(())
}

fn define(host: &dyn CalendarHost, input: &Value, op: &str, seat: bool) -> Result<Value, SbError> {
    if seat {
        if !input["event_id"].is_null() || input.get("expected_rev").is_some_and(|v| v.as_u64() != Some(0)) {
            return Err(SbError::new(ErrorCode::NotPermitted, "A seat can only create a new event."));
        }
        if !input["subject_ids"].as_array().is_some_and(|ids| !ids.is_empty() && ids.iter().all(|id| id.as_str().is_some_and(|s| !s.trim().is_empty()))) {
            return Err(invalid("Include at least one subject in a seat's event."));
        }
    }
    let port = host.port();
    let name = str_of(input, "name").ok_or_else(|| invalid("Add what it is, for example fansign."))?.to_owned();
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(invalid(format!("A name is at most {MAX_NAME_CHARS} characters; shorten it.")));
    }
    let mut others: Vec<String> = Vec::new();
    for n in text_list(input, "other_names") {
        if n.chars().count() > MAX_OTHER_NAME_CHARS {
            return Err(invalid(format!("Another name is at most {MAX_OTHER_NAME_CHARS} characters; shorten it.")));
        }
        let fold = voxvulgi_annotations::fold_tag_name(&n);
        if fold != voxvulgi_annotations::fold_tag_name(&name) && !others.iter().any(|o| voxvulgi_annotations::fold_tag_name(o) == fold) {
            others.push(n);
        }
    }
    if others.len() > MAX_OTHER_NAMES {
        return Err(invalid(format!("An event has at most {MAX_OTHER_NAMES} other names; remove one.")));
    }
    let kind = str_of(input, "kind").unwrap_or("other");
    if !KINDS.contains(&kind) {
        return Err(invalid("Choose a kind of the list (fansign, music_show, ... other)."));
    }
    let start: When = serde_json::from_value(input["when"]["start"].clone()).map_err(|_| invalid("Send when as {start: {value, precision}, end}."))?;
    let end: Option<When> = input["when"].get("end").cloned().filter(|v| !v.is_null()).map(serde_json::from_value).transpose().map_err(|_| invalid("Send when.end as {value, precision} or null."))?;
    let b = bounds(&start, end.as_ref())?;
    let zone = place_text(input, "zone")?;
    let (start_ms, offset_min) = timing(&start, zone.as_deref(), input, b.earliest);
    let mut subjects: Vec<String> = text_list(input, "subject_ids").iter().map(|s| normal_id(s)).collect::<BTreeSet<_>>().into_iter().collect();
    for s in &subjects {
        voxvulgi_subjects::check_subject_id(s)?;
    }
    let found = voxvulgi_subjects::rows::subject_rows_by_key(port, &subjects)?;
    if found.iter().filter(|r| r.is_active()).count() != subjects.len() {
        return Err(invalid("A subject was deleted or merged; choose the subjects again."));
    }
    let existing = match str_of(input, "event_id") {
        Some(id) => Some(event_map(port, &[id.to_owned()])?.remove(id).ok_or_else(|| SbError::new(ErrorCode::NotFound, "This event is not known; reload the calendar."))?),
        None => None,
    };
    if let (Some(e), Some(rev)) = (&existing, input.get("expected_rev").and_then(Value::as_u64)) {
        if e.rev != rev {
            return Err(SbError::new(ErrorCode::RevConflict, "This event changed since you opened it; reload it."));
        }
    }
    let definer = if seat { "agent" } else { "operator" };
    let mut row = existing.clone().unwrap_or_else(|| {
        let event_id = if seat {
            // Different seats and new operation IDs converge on one occurrence.
            let key = json!(["agent", subjects, voxvulgi_annotations::fold_tag_name(&name), kind, start.value, end.as_ref().map(|e| &e.value)]);
            event_id_of(&voxvulgi_adopt::canonical_json(&key))
        } else {
            event_id_of(&format!("quick\n{op}"))
        };
        EventRow { event_id, origin: "quick".into(), confirm_state: "confirmed".into(), label_basis: Some(definer.into()), ..voxvulgi_calendar::plans::empty_event() }
    });
    let vault = row.origin == "vault";
    let before = row.clone();
    subjects.sort();
    row.name = name;
    row.names_json = list_json(&others);
    row.kind = kind.to_owned();
    row.when_json = voxvulgi_adopt::canonical_json(&json!({"start": start, "end": end}));
    row.precision = start.precision.as_str().into();
    (row.earliest_day, row.latest_day, row.sort_day) = (b.earliest, b.latest, b.earliest);
    (row.start_ms, row.offset_min, row.zone) = (start_ms, offset_min, zone);
    row.venue = place_text(input, "venue")?;
    row.city = place_text(input, "city")?;
    row.subjects_json = list_json(&subjects);
    timeline_fields(&mut row, input, existing.is_none(), seat, host.gate().now_ms)?;
    if vault {
        let fields = |e: &EventRow| { let mut v = e.def_after(); v["subject_ids"] = Value::Null; v["zone"] = Value::Null; v["offset_min"] = Value::Null; v };
        if fields(&row) != fields(&before) {
            return Err(invalid("From your notes: edit it in your notes."));
        }
        row = EventRow { subjects_json: row.subjects_json, ..before };
    }
    if existing.as_ref().is_some_and(|e| !e.is_active()) {
        return Err(invalid("This event was deleted or merged; it cannot be edited."));
    }
    let mut writer = ChunkWriter::one_shot(host, "sourcebook.calendar.event.define", op, &op_hash(input));
    let saved = writer.save(1, &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| {
        Ok(vec![plan_event_parts(port, std::slice::from_ref(&row), &[EventPart::Def], definer, ctx)?])
    })?;
    let now = event_map(port, std::slice::from_ref(&row.event_id))?.remove(&row.event_id);
    let mut touched: Vec<String> = row.subject_ids();
    touched.extend(existing.iter().flat_map(|e| e.subject_ids()));
    let changed = !seat || saved.lines_of(EntryKind::EventDef) != 0;
    let syncs = if changed && now.as_ref().is_some_and(|e| e.is_confirmed()) { sync_subjects(host, touched) } else { Vec::new() };
    Ok(json!({"event_id": row.event_id, "rev": now.map_or(0, |e| e.rev), "created": existing.is_none() && changed, "sync_run_ids": syncs}))
}

fn confirm(host: &dyn CalendarHost, input: &Value, op: &str) -> Result<Value, SbError> {
    let confirmed = input.get("confirmed").and_then(Value::as_bool).ok_or_else(|| invalid("Send confirmed true or false."))?;
    let state = if confirmed { "confirmed" } else { "unconfirmed" };
    if let Some(import_id) = str_of(input, "import_id") {
        if str_of(input, "label_basis") != Some("authority") {
            return Err(invalid("The one bulk confirm is for events from the authority list (label_basis authority)."));
        }
        let import_id = import_id.to_owned();
        let state = state.to_owned();
        let answer = run(host, RUN_BULK, Some(op), input, move |host, ctx| {
            let now = host.gate().now_ms;
            let events: Vec<EventRow> = events_of_import(host.port(), &import_id)?.into_iter()
                .filter(|e| !confirmed || e.can_confirm(now))
                .filter(|e| e.is_active() && e.label_basis.as_deref() == Some("authority") && e.confirm_state != state).map(|e| EventRow { confirm_state: state.clone(), ..e }).collect();
            let mut writer = ChunkWriter::new(host, "sourcebook.calendar.event.confirm", RUN_BULK, &ctx.run_id);
            let mut changes = Vec::new();
            let (changed, unchanged) = write_events(&mut writer, host, &events, EventPart::Confirm, &mut changes)?;
            keep_changes(&ctx.run_id, changes);
            let syncs = sync_subjects(host, events.iter().flat_map(|e| e.subject_ids()));
            Ok(json!({"changed": changed, "unchanged": unchanged, "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms, "sync_run_ids": syncs}))
        })?;
        return Ok(json!({"changed": Value::Null, "unchanged": Value::Null, "run_id": answer["run_id"], "sync_run_ids": []}));
    }
    let ids: Vec<String> = text_list(input, "event_ids");
    if ids.is_empty() || ids.len() > 500 || !ids.iter().all(|i| voxvulgi_calendar::is_hex64(i)) {
        return Err(invalid("Send 1 to 500 event_ids (64 hex characters each)."));
    }
    let current = event_map(host.port(), &ids)?;
    let wanted: Vec<EventRow> = current.into_values().filter(EventRow::is_active).map(|e| EventRow { confirm_state: state.to_owned(), ..e }).collect();
    let mut writer = ChunkWriter::one_shot(host, "sourcebook.calendar.event.confirm", op, &op_hash(input));
    let mut changes = Vec::new();
    let (changed, unchanged) = write_events(&mut writer, host, &wanted, EventPart::Confirm, &mut changes)?;
    keep_changes(op, changes);
    let syncs = sync_subjects(host, wanted.iter().flat_map(|e| e.subject_ids()));
    Ok(json!({"changed": changed, "unchanged": unchanged + (ids.len() as u64).saturating_sub(changed + unchanged), "run_id": op, "sync_run_ids": syncs}))
}

fn retire(host: &dyn CalendarHost, input: &Value, operation_id: Option<&str>) -> Result<Value, SbError> {
    let event_id = hex_of(input, "event_id")?;
    let into = str_of(input, "into_event_id").map(str::to_owned);
    let port = host.port();
    let source = event_map(port, std::slice::from_ref(&event_id))?.remove(&event_id).filter(EventRow::is_active).ok_or_else(|| invalid("This event was already deleted or merged; reload the calendar."))?;
    let target = match &into {
        Some(t) if *t == event_id => return Err(invalid("Merge an event into another event.")),
        Some(t) => Some(event_map(port, std::slice::from_ref(t))?.remove(t).filter(EventRow::is_active).ok_or_else(|| invalid("The event to merge into was deleted or merged; choose another."))?),
        None => None,
    };
    let mut target_names: Vec<String> = Vec::new();
    if let Some(t) = &target {
        target_names = t.names();
        for n in std::iter::once(source.name.clone()).chain(source.names()) {
            let fold = voxvulgi_annotations::fold_tag_name(&n);
            if fold != voxvulgi_annotations::fold_tag_name(&t.name) && !target_names.iter().any(|o| voxvulgi_annotations::fold_tag_name(o) == fold) {
                target_names.push(n.chars().take(MAX_OTHER_NAME_CHARS).collect());
            }
        }
        if target_names.len() > MAX_OTHER_NAMES {
            return Err(invalid(format!("{} would have more than {MAX_OTHER_NAMES} other names; remove some first.", t.name)));
        }
    }
    run(host, RUN_RETIRE, operation_id, input, move |host, ctx| {
        let mut writer = ChunkWriter::new(host, "sourcebook.calendar.event.retire", RUN_RETIRE, &ctx.run_id);
        let mut changes = Vec::new();
        let gone = EventRow { state: if target.is_some() { "merged".into() } else { "deleted".into() }, merged_into: target.as_ref().map(|t| t.event_id.clone()), ..source.clone() };
        if let Some(t) = &target {
            let port = host.port();
            let mut moved: Vec<PlacementRow> = Vec::new();
            let theirs: BTreeSet<String> = placements_of_event(port, &t.event_id)?.into_iter().map(|p| p.item_id).collect();
            for p in placements_of_event(port, &source.event_id)?.into_iter().filter(|p| p.state != "withdrawn") {
                if !theirs.contains(&p.item_id) && (p.state != "by_date" || t.is_confirmed()) {
                    moved.push(PlacementRow { event_id: t.event_id.clone(), how: "merged".into(), rev: 0, field_save: BTreeMap::new(), ..p.clone() });
                }
                if p.state != "rejected" {
                    moved.push(PlacementRow { state: "withdrawn".into(), ..p });
                }
            }
            voxvulgi_calendar::placement::write_placements(&mut writer, host, moved, &ctx.cancel, &mut changes)?;
            let mut attachments = Vec::new();
            let on_target = attachments_of_event(port, &t.event_id)?;
            let mut active_on_target = on_target.iter().filter(|a| a.state == "active").count();
            let mut copies: Vec<(Option<voxvulgi_calendar::rows::AttachmentRow>, voxvulgi_calendar::rows::AttachmentRow)> = Vec::new();
            for a in attachments_of_event(port, &source.event_id)?.into_iter().filter(|a| a.state == "active") {
                let id = attachment_id_of(&t.event_id, a.link.as_deref().or(a.scrape_id.as_deref()).unwrap_or_default());
                let had = on_target.iter().find(|h| h.attachment_id == id).cloned();
                if active_on_target < MAX_ATTACHMENTS && had.as_ref().is_none_or(|h| h.state != "active") {
                    let copy = voxvulgi_calendar::rows::AttachmentRow { attachment_id: id, event_id: t.event_id.clone(), state: "active".into(), rev: 0, field_save: BTreeMap::new(), ..a.clone() };
                    active_on_target += 1;
                    attachments.push(copy.clone());
                    copies.push((had, copy));
                }
                changes.push(Change::Attachment { before: a.clone(), after: voxvulgi_calendar::rows::AttachmentRow { state: "removed".into(), ..a.clone() } });
                attachments.push(voxvulgi_calendar::rows::AttachmentRow { state: "removed".into(), ..a });
            }
            let names = EventRow { names_json: list_json(&target_names), ..t.clone() };
            let saved = writer.save(attachments.len() + 1, &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_attachment(port, &attachments, ctx)?, plan_event_parts(port, std::slice::from_ref(&names), &[EventPart::Def], "operator", ctx)?]))?;
            // D7: the target's appended names and its copied attachments are part of the run, so Undo reverts them.
            if saved.applied {
                if names.names_json != t.names_json {
                    changes.push(Change::Event { part: EventPart::Def, before: t.clone(), after: EventRow { def_source: Some("operator".into()), ..names.clone() } });
                }
                for (had, copy) in copies {
                    let before = had.unwrap_or_else(|| voxvulgi_calendar::rows::AttachmentRow { state: "removed".into(), ..copy.clone() });
                    changes.push(Change::Attachment { before, after: copy });
                }
            }
        }
        write_events(&mut writer, host, std::slice::from_ref(&gone), EventPart::State, &mut changes)?;
        keep_changes(&ctx.run_id, changes);
        let mut subjects = source.subject_ids();
        subjects.extend(target.iter().flat_map(|t| t.subject_ids()));
        let syncs = sync_subjects(host, subjects);
        Ok(json!({"state": gone.state, "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms, "sync_run_ids": syncs}))
    })
}

fn import_retire(host: &dyn CalendarHost, input: &Value, operation_id: Option<&str>) -> Result<Value, SbError> {
    let import_id = hex_of(input, "import_id")?;
    let active = input.get("active").and_then(Value::as_bool).ok_or_else(|| invalid("Send active true (bring back) or false (remove)."))?;
    run(host, RUN_IMPORT_RETIRE, operation_id, input, move |host, ctx| {
        let (from, to) = if active { ("deleted", "active") } else { ("active", "deleted") };
        let wanted: Vec<EventRow> = events_of_import(host.port(), &import_id)?.into_iter()
            .filter(|e| e.state == from && !e.is_confirmed() && e.def_source.as_deref() != Some("operator")).map(|e| EventRow { state: to.into(), ..e }).collect();
        let mut writer = ChunkWriter::new(host, "sourcebook.calendar.import.retire", RUN_IMPORT_RETIRE, &ctx.run_id);
        let mut changes = Vec::new();
        let (changed, _) = write_events(&mut writer, host, &wanted, EventPart::State, &mut changes)?;
        if let Some(record) = voxvulgi_calendar::rows::import_rows(host.port(), std::slice::from_ref(&import_id))?.into_iter().next() {
            let after = voxvulgi_calendar::rows::ImportRow { state: if active { "active".into() } else { "removed".into() }, ..record.clone() };
            writer.save(1, &mut |port: &dyn voxvulgi_kernel::StorePort, sctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_import_record(port, std::slice::from_ref(&after), sctx)?]))?;
            changes.push(Change::Import { before: record, after });
        }
        keep_changes(&ctx.run_id, changes);
        Ok(json!({"changed": changed, "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms}))
    })
}

/// The items a `placement.set` names: `item_ids`, a brought-in batch's day, or a book's day.
fn placement_items(host: &dyn CalendarHost, input: &Value) -> Result<Vec<String>, SbError> {
    let mut ids: Vec<String> = if let Some(list) = input.get("item_ids").and_then(Value::as_array) {
        let ids: Vec<String> = list.iter().filter_map(Value::as_str).map(normal_id).collect();
        if ids.iter().any(|i| !voxvulgi_kernel::ItemId::is_valid(i)) {
            return Err(invalid("Send item_ids of library items."));
        }
        ids
    } else if let Some(b) = input.get("batch_day") {
        let batch = hex_of(b, "batch_id")?;
        let lane = str_of(b, "lane").unwrap_or("visible").to_owned();
        let day = b.get("day").and_then(Value::as_u64).ok_or_else(|| invalid("Send batch_day.day as YYYYMMDD."))? as u32;
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let page = voxvulgi_adopt::shelf_page(host.port(), &voxvulgi_adopt::ShelfRequest { batch_id: batch.clone(), lane: lane.clone(), day: Some(day), cursor, limit: 400 })?;
            out.extend(page.rows.into_iter().filter(|r| !r.hidden).map(|r| r.item_id));
            if page.next_cursor.is_none() || out.len() > MAX_PLACE_IDS {
                break;
            }
            cursor = page.next_cursor;
        }
        out
    } else if let Some(b) = input.get("book_day") {
        let subject = subject_of(b)?.ok_or_else(|| invalid("Send book_day.subject_id."))?;
        let day = b.get("day").and_then(Value::as_u64).ok_or_else(|| invalid("Send book_day.day as YYYYMMDD."))? as u32;
        let basis = str_of(b, "basis").unwrap_or("uploaded").to_owned();
        voxvulgi_calendar::shelf::unplaced_items(host, &subject)?.0.into_iter().filter(|(_, d, bs)| *d == day && *bs == basis).map(|(id, _, _)| id).collect()
    } else {
        Vec::new()
    };
    ids.sort();
    ids.dedup();
    if ids.len() > MAX_PLACE_IDS {
        return Err(invalid(format!("Place at most {MAX_PLACE_IDS} items at once; select fewer.")));
    }
    Ok(ids)
}

fn placement_set(host: &dyn CalendarHost, input: &Value, op: &str, cancel: &CancelFlag) -> Result<Value, SbError> {
    let port = host.port();
    let event_id = hex_of(input, "event_id")?;
    let event = event_map(port, std::slice::from_ref(&event_id))?.remove(&event_id).filter(EventRow::is_active).ok_or_else(|| invalid("This event was deleted or merged; reload the calendar."))?;
    let action = str_of(input, "action").unwrap_or_default().to_owned();
    let confirm_event = input.get("confirm_event").and_then(Value::as_bool).unwrap_or(false);
    let current: HashMap<String, PlacementRow> = placements_of_event(port, &event_id)?.into_iter().map(|p| (p.item_id.clone(), p)).collect();
    let items = if action == "confirm_named" { current.values().filter(|p| p.state == "by_date" && p.named).map(|p| p.item_id.clone()).collect() } else { placement_items(host, input)? };
    let mut rows: Vec<PlacementRow> = Vec::new();
    let mut unchanged = 0u64;
    for item in &items {
        let have = current.get(item);
        let want = match (action.as_str(), have) {
            ("place", Some(p)) if p.state == "confirmed" => None,
            ("place", Some(p)) => Some(PlacementRow { state: "confirmed".into(), how: "operator".into(), ..p.clone() }),
            ("place", None) => Some(new_placement(&event_id, item, "confirmed", "operator", event.earliest_day)),
            ("confirm" | "confirm_named", Some(p)) if p.state == "by_date" => Some(PlacementRow { state: "confirmed".into(), ..p.clone() }),
            ("reject", Some(p)) if p.state != "rejected" => Some(PlacementRow { state: "rejected".into(), ..p.clone() }),
            ("reject", None) => Some(new_placement(&event_id, item, "rejected", "operator", event.earliest_day)),
            ("remove", Some(p)) if matches!(p.how.as_str(), "operator" | "merged" | "agent") && p.state != "withdrawn" => Some(PlacementRow { state: "withdrawn".into(), ..p.clone() }),
            ("confirm" | "confirm_named" | "reject" | "remove", _) => None,
            _ => return Err(invalid("Send action place, confirm, confirm_named, reject or remove.")),
        };
        match want {
            Some(w) => rows.push(w),
            None => unchanged += 1,
        }
    }
    let confirming = rows.iter().any(|r| r.state == "confirmed");
    if confirming && !event.can_confirm(host.gate().now_ms) {
        return Err(invalid("Only events that have happened can receive confirmed pictures."));
    }
    let needs_confirm = !event.is_confirmed() && confirming;
    if needs_confirm && !confirm_event {
        return Err(invalid("This event is unconfirmed; confirm it first, or use Confirm and place."));
    }
    let mut writer = ChunkWriter::one_shot(host, "sourcebook.calendar.placement.set", op, &op_hash(input));
    let mut changes = Vec::new();
    let mut event_confirmed = false;
    if needs_confirm {
        let wanted = EventRow { confirm_state: "confirmed".into(), ..event.clone() };
        let saved = writer.save(1, &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_event_confirm(port, std::slice::from_ref(&wanted), ctx)?]))?;
        if saved.applied {
            event_confirmed = true;
            changes.push(Change::Event { part: EventPart::Confirm, before: event.clone(), after: wanted });
        }
    }
    let changed = voxvulgi_calendar::placement::write_placements(&mut writer, host, rows, cancel, &mut changes)?;
    keep_changes(op, changes);
    Ok(json!({"changed": changed, "unchanged": unchanged, "event_confirmed": event_confirmed, "run_id": op}))
}

fn attach_start(host: &dyn CalendarHost, input: &Value, operation_id: Option<&str>) -> Result<Value, SbError> {
    let batch_id = hex_of(input, "batch_id")?;
    let subject_id = subject_of(input)?.ok_or_else(|| invalid("Choose a subject (subject_id)."))?;
    let preview_hash = str_of(input, "preview_hash").unwrap_or_default().to_owned();
    let gate = host.gate();
    run(host, RUN_ATTACH, operation_id, input, move |host, ctx| {
        let start = voxvulgi_calendar::placement::AttachStart { batch_id, subject_id, preview_hash, run_id: ctx.run_id.clone(), actor: gate.actor, actor_verified: gate.actor_verified };
        voxvulgi_calendar::placement::attach_batch_run(host, &start, ctx, &ctx.cancel)
    })
}

/// The page's notes line: `{folder_set, state, changed}`.
fn notes_line(host: &dyn CalendarHost) -> Value {
    let status = notes_status(host);
    let changed = notes_folder(&host.app_data()).is_some_and(|f| status["state"] == "ok" && notes_changed(&RealVaultFs, &f));
    json!({"folder_set": !status["folder"].is_null(), "state": status["state"], "changed": changed})
}

/// `sourcebook.calendar.notes.status`'s answer.
pub fn notes_status(host: &dyn CalendarHost) -> Value {
    let Some(folder) = notes_folder(&host.app_data()) else {
        return json!({"folder": Value::Null, "state": "not_set", "reason": Value::Null, "files": {"event_log": Value::Null, "planned_log": Value::Null}, "events": 0, "planned": 0, "not_dated": 0, "gone": 0, "unmatched": [], "read_at_ms": Value::Null});
    };
    let refusal = folder_refusal(&RealVaultFs, &folder, &host.app_data(), &host.data_root());
    let state = match refusal {
        None => "ok",
        Some(r) if r.contains("does not exist") || r.contains("no timeline") => "unavailable",
        Some(_) => "refused",
    };
    let last = last_read().filter(|s| s.folder == folder.display().to_string()).unwrap_or_default();
    let file = |f: &crate::vault::LogFacts| json!({"size": f.size, "modified_ms": f.modified_ms, "lines": f.lines, "unreadable": f.unreadable});
    json!({
        "folder": folder.display().to_string(), "state": state, "reason": refusal, "files": {"event_log": file(&last.event_log), "planned_log": file(&last.planned_log)},
        "events": last.events, "planned": last.planned, "not_dated": last.not_dated, "gone": last.gone, "unmatched": last.unmatched,
        "read_at_ms": (last.read_at_ms > 0).then_some(last.read_at_ms),
    })
}

fn notes_set(host: &dyn CalendarHost, input: &Value) -> Result<Value, SbError> {
    let folder = str_of(input, "folder").map(std::path::PathBuf::from);
    if let Some(f) = &folder {
        if let Some(why) = folder_refusal(&RealVaultFs, f, &host.app_data(), &host.data_root()) {
            return Err(invalid(why));
        }
    }
    save_notes_folder(&host.app_data(), folder.as_deref(), &host.new_ids(1).remove(0))?;
    Ok(notes_status(host))
}

fn notes_refresh(host: &dyn CalendarHost, input: &Value, operation_id: Option<&str>) -> Result<Value, SbError> {
    let folder = notes_folder(&host.app_data()).ok_or_else(|| invalid("Choose your notes folder first."))?;
    if let Some(why) = folder_refusal(&RealVaultFs, &folder, &host.app_data(), &host.data_root()) {
        return Err(invalid(why));
    }
    if !input.get("force").and_then(Value::as_bool).unwrap_or(false) && !notes_changed(&RealVaultFs, &folder) {
        return Ok(json!({"run_id": Value::Null, "unchanged": true}));
    }
    let mut answer = run(host, RUN_VAULT, operation_id, input, |host, ctx| crate::vault::refresh_run(host, &RealVaultFs, ctx, &ctx.cancel))?;
    answer["unchanged"] = json!(false);
    Ok(answer)
}

fn notes_match(host: &dyn CalendarHost, input: &Value, op: &str) -> Result<Value, SbError> {
    let vault_id = str_of(input, "vault_id").filter(|v| v.len() <= 200).ok_or_else(|| invalid("Send the vault_id of a notes id."))?.to_owned();
    let subject = subject_of(input)?;
    let port = host.port();
    let folder = notes_folder(&host.app_data()).ok_or_else(|| invalid("Choose your notes folder first."))?;
    let read = read_vault(&RealVaultFs, &folder)?;
    let link = VaultLinkRow { vault_id: vault_id.clone(), subject_id: subject.clone(), by: "operator".into(), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None };
    let mut links: BTreeMap<String, Option<String>> = voxvulgi_calendar::rows::all_vault_links(port)?.into_iter().map(|l| (l.vault_id, l.subject_id)).collect();
    links.insert(vault_id.clone(), subject);
    let subjects = voxvulgi_calendar::rows::active_subject_names(port)?;
    let mut events: Vec<EventRow> = Vec::new();
    for e in read.entities.iter().filter(|e| e.people.contains(&vault_id)) {
        let ids: BTreeSet<String> = e.people.iter().filter_map(|p| links.get(p).cloned().unwrap_or_else(|| crate::vault::match_member(p, &subjects))).collect();
        if let Some(row) = crate::vault::vault_event(e, &ids.into_iter().collect::<Vec<_>>()) {
            if let Some(have) = event_map(port, std::slice::from_ref(&row.event_id))?.remove(&row.event_id) {
                events.push(EventRow { subjects_json: row.subjects_json, ..have });
            }
        }
    }
    let mut writer = ChunkWriter::one_shot(host, "sourcebook.calendar.notes.match", op, &op_hash(input));
    let saved = writer.save(events.len() + 1, &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_vault_links(port, std::slice::from_ref(&link), ctx)?, plan_event_parts(port, &events, &[EventPart::Def], "vault", ctx)?]))?;
    Ok(json!({"changed": saved.lines_of(EntryKind::VaultLink) > 0, "events_updated": saved.lines_of(EntryKind::EventDef)}))
}

/// Saves the notes folder setting (None clears it): `<name>.<id>.part` written with create_new,
/// then renamed over the setting (lead decision mt02-stubs). Nothing in the notes is touched.
pub fn save_notes_folder(app_data: &std::path::Path, folder: Option<&std::path::Path>, unique: &str) -> Result<(), SbError> {
    use std::io::Write;
    let target = crate::vault::setting_path(app_data);
    let fail = |e: std::io::Error| SbError::new(voxvulgi_kernel::ErrorCode::StoreUnavailable, format!("The notes folder setting could not be saved ({e})."));
    std::fs::create_dir_all(target.parent().unwrap_or(app_data)).map_err(fail)?;
    let part = target.with_file_name(format!("{}.{unique}.part", crate::vault::NOTES_SETTING));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&part).map_err(fail)?;
    let line = folder.map(|f| format!("{}\n", f.display())).unwrap_or_default();
    file.write_all(line.as_bytes()).and_then(|()| file.sync_all()).map_err(fail)?;
    drop(file);
    std::fs::rename(&part, &target).map_err(fail)
}

/// One http or https link of at most 2,048 characters without spaces.
pub fn check_link(text: &str) -> Result<String, SbError> {
    let t = text.trim();
    let scheme = t.split_once("://").map(|(s, rest)| (s.to_ascii_lowercase(), rest));
    match scheme {
        Some((s, rest)) if (s == "http" || s == "https") && !rest.is_empty() && t.chars().count() <= MAX_LINK_CHARS && !t.chars().any(char::is_whitespace) => Ok(t.to_owned()),
        _ => Err(invalid("Paste a link or a picture; text is not read.")),
    }
}

/// Attaches a link or an uploaded picture; a refused upload removes its own staging name (D16).
fn attachment_add(host: &dyn CalendarHost, input: &Value, op: &str) -> Result<Value, SbError> {
    let answer = attachment_add_checked(host, input, op);
    if let (Err(_), None, Some(upload)) = (&answer, input.get("link"), str_of(input, "upload_id")) {
        voxvulgi_calendar::attach::discard_upload(&host.data_root(), upload);
    }
    answer
}

fn attachment_add_checked(host: &dyn CalendarHost, input: &Value, op: &str) -> Result<Value, SbError> {
    let port = host.port();
    let event_id = hex_of(input, "event_id")?;
    event_map(port, std::slice::from_ref(&event_id))?.remove(&event_id).filter(EventRow::is_active).ok_or_else(|| invalid("This event was deleted or merged; reload the calendar."))?;
    let active = attachments_of_event(port, &event_id)?.iter().filter(|a| a.state == "active").count();
    if active >= MAX_ATTACHMENTS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("An event holds at most {MAX_ATTACHMENTS} attachments; remove one first.")));
    }
    let (row, reused) = if let Some(link) = input.get("link").and_then(Value::as_str) {
        let link = check_link(link)?;
        let id = attachment_id_of(&event_id, &link);
        (voxvulgi_calendar::rows::AttachmentRow { attachment_id: id, event_id: event_id.clone(), kind: "link".into(), link: Some(link), scrape_id: None, file_type: None, size: None, state: "active".into(), added_at_ms: host.gate().now_ms, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None, created_at_ms: 0, updated_at_ms: 0 }, false)
    } else {
        let upload = str_of(input, "upload_id").ok_or_else(|| invalid("Send a link, or upload_id with sha256 and size."))?;
        let size = input.get("size").and_then(Value::as_u64).ok_or_else(|| invalid("Send the picture's size."))?;
        let stored = voxvulgi_calendar::attach::finish_upload(&host.data_root(), upload, str_of(input, "sha256").unwrap_or_default(), size)?;
        let id = attachment_id_of(&event_id, &stored.scrape_id);
        (voxvulgi_calendar::rows::AttachmentRow { attachment_id: id, event_id: event_id.clone(), kind: "picture".into(), link: None, scrape_id: Some(stored.scrape_id), file_type: Some(stored.file_type), size: Some(stored.size), state: "active".into(), added_at_ms: host.gate().now_ms, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None, created_at_ms: 0, updated_at_ms: 0 }, stored.reused_file)
    };
    let mut writer = ChunkWriter::one_shot(host, "sourcebook.calendar.attachment.add", op, &op_hash(input));
    writer.save(1, &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_attachment(port, std::slice::from_ref(&row), ctx)?]))?;
    Ok(json!({"attachment_id": row.attachment_id, "kind": row.kind, "scrape_id": row.scrape_id, "type": row.file_type, "size": row.size, "reused_file": reused}))
}

fn attachment_set(host: &dyn CalendarHost, input: &Value, op: &str) -> Result<Value, SbError> {
    let id = hex_of(input, "attachment_id")?;
    let state = str_of(input, "state").filter(|s| matches!(*s, "active" | "removed")).ok_or_else(|| invalid("Send state active or removed."))?;
    let row = attachment_rows(host.port(), std::slice::from_ref(&id))?.into_iter().next().ok_or_else(|| SbError::new(ErrorCode::NotFound, "This attachment is not known; reload the event."))?;
    if state == "active" && row.state != "active" && attachments_of_event(host.port(), &row.event_id)?.iter().filter(|a| a.state == "active").count() >= MAX_ATTACHMENTS {
        return Err(SbError::new(ErrorCode::TooLarge, format!("An event holds at most {MAX_ATTACHMENTS} attachments; remove one first.")));
    }
    let wanted = voxvulgi_calendar::rows::AttachmentRow { state: state.to_owned(), ..row.clone() };
    let mut writer = ChunkWriter::one_shot(host, "sourcebook.calendar.attachment.set", op, &op_hash(input));
    let saved = writer.save(1, &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_attachment(port, std::slice::from_ref(&wanted), ctx)?]))?;
    Ok(json!({"changed": saved.lines_of(EntryKind::EventAttach) > 0}))
}

fn attachment_read(host: &dyn CalendarHost, input: &Value) -> Result<Value, SbError> {
    let id = hex_of(input, "attachment_id")?;
    let row = attachment_rows(host.port(), std::slice::from_ref(&id))?.into_iter().next().filter(|a| a.kind == "picture").ok_or_else(|| SbError::new(ErrorCode::NotFound, "This picture attachment is not known; reload the event."))?;
    let (scrape, kind, size) = (row.scrape_id.unwrap_or_default(), row.file_type.unwrap_or_default(), row.size.unwrap_or(0));
    let offset = input.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let length = input.get("length").and_then(Value::as_u64).unwrap_or(voxvulgi_calendar::PART_BYTES as u64) as usize;
    let bytes = voxvulgi_calendar::attach::read_part(&host.data_root(), &scrape, &kind, offset, length)?;
    Ok(json!({"data_base64": voxvulgi_calendar::attach::encode_base64(&bytes), "size": size, "type": kind, "eof": offset + bytes.len() as u64 >= size}))
}

/// Writes back what a run changed, only where the row still holds the run's value.
fn undo(host: &dyn CalendarHost, run_id: &str) -> Result<Value, SbError> {
    let changes = changes_of(run_id).ok_or_else(|| invalid("Undo is no longer available for this change (VoxVulgi restarted or it was already undone)."))?;
    let port = host.port();
    let (mut events, mut placements, mut attachments, mut imports, mut skipped) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), 0u64);
    for change in changes.into_iter().rev() {
        match change {
            Change::Event { part, before, after } => {
                let now = event_map(port, std::slice::from_ref(&after.event_id))?.remove(&after.event_id);
                let holds = now.as_ref().is_some_and(|n| match part {
                    EventPart::Confirm => n.confirm_after() == after.confirm_after(),
                    EventPart::State => n.state_after() == after.state_after(),
                    EventPart::Def => n.def_after() == after.def_after(),
                });
                if holds { events.push((part, before)) } else { skipped += 1 }
            }
            Change::Placement { before, after, identity } => {
                let now = placement_rows(port, &[placement_key(&after.event_id, &after.item_id)])?.into_iter().next();
                if now.as_ref().is_some_and(|n| n.after() == after.after()) {
                    let row = before.unwrap_or_else(|| PlacementRow { state: "withdrawn".into(), ..after });
                    placements.push(PlacementWant { row, identity });
                } else {
                    skipped += 1;
                }
            }
            Change::Attachment { before, after } => {
                let now = attachment_rows(port, std::slice::from_ref(&after.attachment_id))?.into_iter().next();
                if now.is_some_and(|n| n.after() == after.after()) { attachments.push(before) } else { skipped += 1 }
            }
            Change::Import { before, after } => {
                let now = voxvulgi_calendar::rows::import_rows(port, std::slice::from_ref(&after.import_id))?.into_iter().next();
                if now.is_some_and(|n| n.state == after.state) { imports.push(before) } else { skipped += 1 }
            }
        }
    }
    let mut writer = ChunkWriter::new(host, "sourcebook.calendar.undo", "calendar_undo", run_id);
    let mut written = 0u64;
    for part in [EventPart::Confirm, EventPart::State, EventPart::Def] {
        let rows: Vec<EventRow> = events.iter().filter(|(p, _)| *p == part).map(|(_, r)| r.clone()).collect();
        // A Def change goes back with its own definer (D8: operator only from an operator save).
        let sources: BTreeSet<String> = rows.iter().map(|r| r.def_source.clone().unwrap_or_else(|| "operator".into())).collect();
        for source in sources {
            let of: Vec<EventRow> = rows.iter().filter(|r| r.def_source.as_deref().unwrap_or("operator") == source).cloned().collect();
            for chunk in of.chunks(CHUNK_ROWS) {
                let saved = writer.save(chunk.len(), &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_event_parts(port, chunk, &[part], &source, ctx)?]))?;
                written += saved.rows_of("sb_event");
            }
        }
    }
    for chunk in placements.chunks(CHUNK_ROWS) {
        written += writer.save(chunk.len(), &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_live_placements(port, chunk, ctx)?]))?.rows_of("sb_placement");
    }
    if !attachments.is_empty() || !imports.is_empty() {
        let saved = writer.save(attachments.len() + imports.len(), &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_attachment(port, &attachments, ctx)?, plan_import_record(port, &imports, ctx)?]))?;
        written += saved.rows_of("sb_attachment") + saved.rows_of("sb_cal_import");
    }
    forget_changes(run_id);
    Ok(json!({"written": written, "skipped_changed_since": skipped}))
}
