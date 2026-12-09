//! The four `sourcebook.depth.*` commands (interface.commands) and their dispatch: three reads that
//! work in Safe Mode and show the last measured colours, and `sourcebook.depth.check`, which needs
//! an operation id and is refused in Safe Mode and while Sourcebook saves are off.

use serde_json::{json, Value};
use voxvulgi_kernel::when::{day_of, is_real_day};
use voxvulgi_kernel::{CancelFlag, CommandDescriptor, Effect, ErrorCode, OperationId, SbError};

use crate::run::{pending_run, request, Request};
use crate::{default_offset, WalksHost, MAX_RUN_SUBJECTS};

const fn d(name: &'static str, effect: Effect, summary: &'static str) -> CommandDescriptor {
    CommandDescriptor { name, effect, max_input_bytes: 4 * 1024, summary }
}

/// The four commands; the host's registry serves them after voxvulgi_calendar_io's.
pub const DESCRIPTORS: &[CommandDescriptor] = &[
    d("sourcebook.depth.event", Effect::Read, "How far VoxVulgi dug for one event, per known source: {event_id, today?}; {event_id, upcoming, colour, colour_reason, depth, as_of_ms, sources, more_sources, run_id}."),
    d("sourcebook.depth.sources", Effect::Read, "How far each source of a subject was read: {subject_id}; {subject_id, sources, counts, run_id, elapsed_ms}."),
    d("sourcebook.depth.out_of_reach", Effect::Read, "The accounts of brought-in old jobs that VoxVulgi cannot read: {subject_id|null, query|null}; {sources, total, linked_total, elapsed_ms}."),
    d("sourcebook.depth.check", Effect::Write, "Measure the sources again and compute the colours: {subject_id? | event_id?}; {run_id, joined}."),
];

/// The refusal of a check in Safe Mode (the calendar's sentence).
pub const SAFE_MODE_SENTENCE: &str = "Calendar changes need normal mode.";
/// The refusal while Sourcebook saves are off (the restore host's sentence).
pub const SAVES_OFF_SENTENCE: &str = "Sourcebook saves are off; check the safety copy in Options.";

fn text<'v>(input: &'v Value, field: &str) -> Option<&'v str> {
    input.get(field).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())
}

fn subject_of(input: &Value) -> Result<Option<String>, SbError> {
    text(input, "subject_id").map(|s| voxvulgi_subjects::check_subject_id(s).map(|_| s.to_owned())).transpose()
}

fn event_of(input: &Value) -> Result<Option<String>, SbError> {
    match text(input, "event_id") {
        None => Ok(None),
        Some(e) if voxvulgi_calendar::is_hex64(e) => Ok(Some(e.to_owned())),
        Some(_) => Err(SbError::invalid_input("Send event_id as 64 hex characters; reload the calendar.")),
    }
}

/// Serves one `sourcebook.depth.*` command.
pub fn dispatch(host: &dyn WalksHost, command: &str, input: &Value, operation_id: Option<&str>, cancel: &CancelFlag) -> Result<Value, SbError> {
    let _ = cancel;
    if !DESCRIPTORS.iter().any(|d| d.name == command) {
        return Err(SbError::invalid_input("Unknown Sourcebook command."));
    }
    let port = host.port();
    match &command["sourcebook.depth.".len()..] {
        "event" => {
            let event = event_of(input)?.ok_or_else(|| SbError::invalid_input("Send event_id as 64 hex characters; reload the calendar."))?;
            let today = input.get("today").and_then(Value::as_u64).map(|d| d as u32).filter(|d| is_real_day(*d)).unwrap_or_else(|| day_of(host.gate().now_ms, default_offset()));
            crate::reads::event_depth(port, &event, today)
        }
        "sources" => {
            let subject = subject_of(input)?.ok_or_else(|| SbError::invalid_input("Choose a subject (subject_id)."))?;
            crate::reads::source_depths(port, &subject)
        }
        "out_of_reach" => crate::reads::out_of_reach(port, subject_of(input)?.as_deref(), text(input, "query")),
        _ => check(host, input, operation_id),
    }
}

/// `sourcebook.depth.check`: a subject (a group's linked members' events too), an event's active
/// subjects, or every active subject and every active event; `{run_id, joined}`.
fn check(host: &dyn WalksHost, input: &Value, operation_id: Option<&str>) -> Result<Value, SbError> {
    if host.gate().safe_mode {
        return Err(SbError::new(ErrorCode::NotReady, SAFE_MODE_SENTENCE));
    }
    if !host.saves_on() {
        return Err(SbError::new(ErrorCode::JournalUnavailable, SAVES_OFF_SENTENCE));
    }
    let op = operation_id.ok_or_else(|| SbError::invalid_input("Send an operation_id (a UUID) with this change."))?;
    OperationId::try_from(op)?;
    let (subject, event) = (subject_of(input)?, event_of(input)?);
    let port = host.port();
    let wanted = match (subject, event) {
        (Some(_), Some(_)) => return Err(SbError::invalid_input("Send subject_id or event_id, not both.")),
        (Some(s), None) => Request { compute: voxvulgi_subjects::sync::concerned_subjects(port, &s)?.into_iter().skip(1).collect(), measure: vec![s], ..Request::default() },
        (None, Some(e)) => {
            let row = voxvulgi_calendar::rows::event_rows(port, std::slice::from_ref(&e))?
                .into_iter()
                .find(|r| r.is_active())
                .ok_or_else(|| SbError::new(ErrorCode::NotFound, "This event no longer exists; reload the calendar."))?;
            Request { measure: row.subject_ids(), events: vec![e], ..Request::default() }
        }
        (None, None) => {
            let mut all = voxvulgi_subjects::sync::active_subject_ids(port)?;
            all.truncate(MAX_RUN_SUBJECTS);
            Request { measure: all, all_events: true, ..Request::default() }
        }
    };
    let before = pending_run();
    let run_id = request(host, wanted).ok_or_else(|| SbError::new(ErrorCode::Busy, "The colours cannot be measured right now; try again in a moment.").with_retry_after(1_000))?;
    Ok(json!({"joined": before.as_deref() == Some(run_id.as_str()), "run_id": run_id}))
}
