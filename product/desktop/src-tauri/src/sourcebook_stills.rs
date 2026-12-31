//! Advance one durable Sourcebook still page or image per desktop claim.

use std::{sync::{Arc, Mutex}, time::Duration};

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;
use voxvulgi_engine::{
    surreal_trial::SurrealTrial,
    surreal_trial_workers::{
        sourcebook_still_job_id, SourcebookStillAttempt, SourcebookStillExecutor,
        SourcebookStillStep,
    },
};
use voxvulgi_sourcebook_host::{
    face_review as review, face_stills as store, still_membership as membership, CommandRequest,
    ErrorCode, Host, ItemId, SbError,
};

use super::{sourcebook_face_review as face, sourcebook_facial_inference as inference};

pub(super) const START: &str = "sourcebook.facial.stills.start";
pub(super) const STATUS: &str = "sourcebook.facial.stills.status";
pub(super) const CONTROL: &str = "sourcebook.facial.stills.control";

pub(super) fn serves(command: &str) -> bool {
    matches!(command, START | STATUS | CONTROL)
}

pub(super) fn descriptors(actions_enabled: bool) -> impl Iterator<Item = Value> {
    [
        (START, "write", "Queue a bounded Sourcebook still analysis run."),
        (STATUS, "read", "Read durable Sourcebook still analysis progress."),
        (CONTROL, "write", "Pause, resume or cancel the current still analysis run."),
    ]
    .into_iter()
    .filter(move |(_, effect, _)| actions_enabled || *effect == "read")
    .map(|(name, effect, summary)| json!({"name": name, "effect": effect, "summary": summary}))
}

struct RunModels {
    models: inference::ReviewModels,
    gallery: face::GalleryCache,
}

pub(super) fn executor(host: Arc<Host>, trial: SurrealTrial) -> SourcebookStillExecutor {
    let models = Mutex::new(None);
    Arc::new(move |attempt, interrupted| {
        let result = step(&host, &trial, &models, attempt, interrupted);
        if !matches!(&result, Ok(SourcebookStillStep::Continue { .. })) || interrupted() {
            if let Ok(mut cached) = models.lock() {
                *cached = None;
            }
        }
        result.map_err(|error| error.to_string())
    })
}

fn step_for_run(run: &store::Run) -> SourcebookStillStep {
    let progress = if run.phase == store::Phase::Complete {
        1.0
    } else if run.manifest_complete && run.manifest_len != 0 {
        run.next_position as f64 / run.manifest_len as f64
    } else {
        0.0
    };
    match run.phase {
        store::Phase::Complete => SourcebookStillStep::Finished { progress },
        store::Phase::Paused => SourcebookStillStep::Paused { progress },
        store::Phase::Cancelled => SourcebookStillStep::Canceled { progress },
        store::Phase::Running => SourcebookStillStep::Continue { progress },
    }
}

/// Waits up to two seconds, so a run held by a long folder move does not spin through queue claims.
fn enter_step<T>(
    enter: impl Fn() -> Result<T, SbError>,
    interrupted: &dyn Fn() -> bool,
    pause: Duration,
) -> Result<Option<T>, SbError> {
    for _ in 0..4 {
        match enter() {
            Ok(entered) => return Ok(Some(entered)),
            Err(error) if error.code == ErrorCode::NotReady => std::thread::sleep(pause),
            Err(error) => return Err(error),
        }
        if interrupted() {
            break;
        }
    }
    Ok(None)
}

fn step(
    host: &Host,
    trial: &SurrealTrial,
    cache: &Mutex<Option<RunModels>>,
    attempt: SourcebookStillAttempt<'_>,
    interrupted: &dyn Fn() -> bool,
) -> Result<SourcebookStillStep, SbError> {
    let port = host.port();
    let workspace = review::workspace(port)?;
    let run = store::read_run(port, &workspace, attempt.run_id)?.ok_or_else(run_missing)?;
    if run.request.job_id != attempt.job_id {
        return Err(review::conflict());
    }
    if run.phase != store::Phase::Running || interrupted() {
        return Ok(step_for_run(&run));
    }
    // A folder move rebinds original paths before it switches the root, so no step may overlap it.
    let Some(_operation) = enter_step(|| host.enter_command(), interrupted, Duration::from_millis(500))? else {
        return Ok(step_for_run(&run));
    };
    let fence = store::JobFence {
        attempt_no: attempt.attempt_no,
        claim_nonce: attempt.claim_nonce.to_owned(),
    };
    if !run.manifest_complete {
        let manifest = read_manifest(&run)?;
        let after = run.manifest_cursor.as_deref()
            .map(serde_json::from_str::<membership::StillCursor>)
            .transpose()
            .map_err(|_| invalid_manifest())?;
        let page = membership::page(port, &manifest, after.as_ref(), store::MAX_PAGE_ROWS as u32)?;
        if interrupted() {
            return Ok(step_for_run(&run));
        }
        let next = page.next.as_ref().map(serde_json::to_string).transpose()
            .map_err(|_| invalid_manifest())?;
        let complete = next.is_none();
        let entries = page.members.into_iter().map(manifest_entry).collect();
        let result = store::append_page(port, &store::PageRequest {
            workspace,
            run_id: run.request.run_id.clone(),
            expected_revision: run.revision,
            after: run.manifest_cursor.clone(),
            next,
            entries,
            complete,
            fence,
        });
        return current_step(host, &run, result.map(|_| ()));
    }
    let item = store::next_item(port, &workspace, &run.request.run_id)?
        .ok_or_else(|| SbError::new(ErrorCode::StoreRefused, "Reopen the still run to verify its final disposition."))?;
    // Keep FILE_SHARE_READ on the verified original until the fenced commit returns.
    let (observed_source, outcome, original) = match item_outcome(host, trial, cache, &run, &item) {
        Err(error) if error.code == ErrorCode::Busy => return Ok(step_for_run(&run)),
        result => result?,
    };
    if interrupted() {
        return Ok(step_for_run(&run));
    }
    let result = store::settle(port, &store::SettleRequest {
        workspace,
        run_id: run.request.run_id.clone(),
        expected_revision: run.revision,
        position: item.position,
        item_id: item.entry.item_id,
        observed_source,
        outcome,
        fence,
    });
    drop(original);
    current_step(host, &run, result.map(|_| ()))
}

fn current_step(
    host: &Host,
    previous: &store::Run,
    result: Result<(), SbError>,
) -> Result<SourcebookStillStep, SbError> {
    let current = store::read_run(host.port(), &previous.request.workspace, &previous.request.run_id)?
        .ok_or_else(run_missing)?;
    if current.revision == previous.revision {
        if result.as_ref().is_err_and(|error| error.code == ErrorCode::Busy) {
            return Ok(step_for_run(&current));
        }
        result?;
        return Err(SbError::new(ErrorCode::StoreRefused, "Refresh the still run before trying its last step again."));
    }
    Ok(step_for_run(&current))
}

fn manifest_entry(member: membership::StillMember) -> store::ManifestEntry {
    use membership::StillDisposition as Read;
    use store::InitialDisposition as Save;
    let initial = match member.disposition {
        Read::Ready => Save::Ready,
        Read::Unavailable => Save::Unavailable,
        Read::Changed => Save::Changed,
        Read::Unverified => Save::Unverified,
    };
    store::ManifestEntry {
        item_id: member.item_id.into(),
        source: member.source.map(|stamp| store::SourceStamp {
            content: stamp.content_sha256,
            revision: stamp.source_revision,
        }),
        initial,
    }
}

fn item_outcome(
    host: &Host,
    trial: &SurrealTrial,
    cache: &Mutex<Option<RunModels>>,
    run: &store::Run,
    item: &store::ManifestItem,
) -> Result<(Option<store::SourceStamp>, store::Outcome, Option<std::fs::File>), SbError> {
    use store::{InitialDisposition, Outcome, SourceStamp};
    let entry = &item.entry;
    let item_id = &entry.item_id;
    let row = match review::source_row(host.port(), item_id) {
        Ok(row) => row,
        Err(error) if error.code == ErrorCode::NotFound => {
            let outcome = match entry.initial {
                InitialDisposition::Ready | InitialDisposition::Unavailable => Outcome::Unavailable,
                InitialDisposition::Changed => Outcome::Changed { observed_content: None },
                InitialDisposition::Unverified => Outcome::Unverified,
            };
            return Ok((None, outcome, None));
        }
        Err(error) => return Err(error),
    };
    let observed = SourceStamp { content: row.source.content.clone(), revision: row.item_revision };
    if row.source.workspace != run.request.workspace {
        return Err(review::conflict());
    }
    if entry.source.as_ref().is_some_and(|stamp| *stamp != observed) {
        let outcome = Outcome::Changed { observed_content: Some(observed.content.clone()) };
        return Ok((Some(observed), outcome, None));
    }
    if entry.initial != InitialDisposition::Ready || entry.source.is_none() {
        let outcome = match entry.initial {
            InitialDisposition::Changed => Outcome::Changed { observed_content: Some(observed.content.clone()) },
            InitialDisposition::Unavailable => Outcome::Unavailable,
            InitialDisposition::Ready | InitialDisposition::Unverified => Outcome::Unverified,
        };
        return Ok((Some(observed), outcome, None));
    }
    let profile = &run.request.profile;
    check_profile(host, run)?;
    if let Some(prior) = review::read_analysis(host.port(), &row.source)? {
        let analysis = prior.analysis;
        if analysis.coverage_complete
            && analysis.held_face_ids.is_empty()
            && analysis.faces.iter().all(|face| face.proposal.is_some())
            && analysis.scope_revision == row.item_revision
            && analysis.gallery_revision == profile.gallery_revision
            && analysis.policy_revision == profile.policy_revision
            && analysis.index_watermark == profile.index_watermark
            && analysis.model_generation == profile.model_generation
        {
            match inference::verify_review_original_in_store(host, trial, item_id, row.item_revision) {
                Ok(file) => {
                    check_profile(host, run)?;
                    return Ok((Some(observed), Outcome::Reused { analysis_revision: prior.rev }, Some(file)));
                }
                Err(error) if error.code == ErrorCode::RevConflict => {
                    return Ok((Some(observed), Outcome::Unverified, None));
                }
                Err(error) => return Err(error),
            }
        }
    }
    let _lane = face::acquire_analysis()?;
    let mut models = cache.lock().map_err(|_| SbError::new(
        ErrorCode::NotReady, "Restart the application to recover the Sourcebook Facial model lane.",
    ))?;
    if models.as_ref().is_none_or(|cached| cached.models.generation != profile.model_generation
        || cached.models.policy_revision != profile.policy_revision)
    {
        *models = Some(RunModels {
            models: inference::review_models(host.frame_paths())?,
            gallery: face::GalleryCache::default(),
        });
    }
    let cached = models.as_mut().ok_or_else(invalid_manifest)?;
    let (outcome, original) = match face::prepare_analysis(host, trial, item_id, row.item_revision, Some(&cached.models), &mut cached.gallery) {
        Ok((analysis, expected_rev, file)) => (Outcome::Analyzed { analysis, expected_rev }, Some(file)),
        Err(error) if error.code == ErrorCode::RevConflict => (Outcome::Unverified, None),
        Err(error) if matches!(error.code, ErrorCode::InvalidInput | ErrorCode::TooLarge | ErrorCode::NotReady) => {
            (Outcome::Failed { code: error.code.as_str().to_ascii_lowercase() }, None)
        }
        Err(error) => return Err(error),
    };
    check_profile(host, run)?;
    Ok((Some(observed), outcome, original))
}

fn check_profile(host: &Host, run: &store::Run) -> Result<(), SbError> {
    let expected = &run.request.profile;
    let active = inference::review_profile(host.frame_paths())?;
    let gallery = review::gallery_revision(host.port(), &run.request.workspace)?;
    if active.generation != expected.model_generation
        || active.policy_revision != expected.policy_revision
        || gallery != expected.gallery_revision
    {
        return Err(SbError::new(
            ErrorCode::RevConflict,
            "The Facial profile or reviewed gallery changed; cancel this run and start a new one.",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Scope {
    Sourcebook,
    AcquisitionJobs { job_ids: Vec<ItemId> },
}

impl Scope {
    fn canonical(self) -> Result<membership::StillScope, SbError> {
        Ok(match self {
            Self::Sourcebook => membership::StillScope::All,
            Self::AcquisitionJobs { mut job_ids } => {
                if job_ids.is_empty() || job_ids.len() > 64 {
                    return Err(SbError::invalid_input("Supply between one and 64 acquisition job IDs."));
                }
                job_ids.sort_unstable();
                job_ids.dedup();
                membership::StillScope::AcquisitionJobs { job_ids }
            }
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    scope: Scope,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    run_id: Option<String>,
    start_position: Option<u64>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    run_id: String,
    expected_revision: u64,
    action: store::Control,
}

fn read_manifest(run: &store::Run) -> Result<membership::StillManifest, SbError> {
    let manifest: membership::StillManifest =
        serde_json::from_str(&run.request.selection_stamp).map_err(|_| invalid_manifest())?;
    if manifest.workspace() != run.request.workspace {
        return Err(invalid_manifest());
    }
    Ok(manifest)
}

fn invalid_manifest() -> SbError {
    SbError::new(ErrorCode::StoreRefused, "The recorded Sourcebook still manifest could not be verified.")
}

fn run_missing() -> SbError {
    SbError::new(ErrorCode::NotFound, "Choose an existing Sourcebook still analysis run.")
}

fn owned(run: &store::Run, request: &CommandRequest) -> bool {
    run.request.actor == request.actor && run.request.actor_verified == request.actor_verified
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, SbError> {
    serde_json::from_value(value.clone())
        .map_err(|_| SbError::invalid_input("Check the Sourcebook still analysis fields."))
}

fn operation(request: &CommandRequest) -> Result<String, SbError> {
    request.operation_id.as_deref().and_then(|id| Uuid::parse_str(id).ok())
        .map(|uuid| uuid.to_string())
        .ok_or_else(|| SbError::invalid_input("Supply a unique operation UUID."))
}

fn queue_unavailable() -> SbError {
    SbError::new(ErrorCode::NotReady, "The desktop queue is unavailable; start VoxVulgi with queue workers.")
}

fn queue_error(_: String) -> SbError {
    SbError::new(ErrorCode::NotReady, "The desktop queue did not acknowledge the still run; refresh or retry the same operation.")
}

pub(super) fn dispatch(host: &Host, request: &CommandRequest) -> Result<Value, SbError> {
    let workspace = review::workspace(host.port())?;
    match request.command.as_str() {
        START => view(host, &start(host, request, workspace)?),
        STATUS => status(host, request, &workspace),
        CONTROL => view(host, &control(host, request, workspace)?),
        _ => Err(SbError::invalid_input("Choose an existing still analysis command.")),
    }
}

fn start(host: &Host, request: &CommandRequest, workspace: String) -> Result<store::Run, SbError> {
    let input: Start = parse(&request.input)?;
    let run_id = operation(request)?;
    let workers = host.sourcebook_queue_workers().ok_or_else(queue_unavailable)?;
    let scope = input.scope.canonical()?;
    let port = host.port();
    let recover = |existing: store::Run| {
        if !owned(&existing, request) || read_manifest(&existing)?.scope() != &scope {
            return Err(SbError::new(ErrorCode::OperationReused, "The operation UUID belongs to a different still run."));
        }
        Ok(existing)
    };
    let run = if let Some(existing) = store::read_run(port, &workspace, &run_id)? {
        recover(existing)?
    } else {
        let manifest = membership::freeze(port, scope.clone())?;
        let selection_stamp = serde_json::to_string(&manifest).map_err(|_| invalid_manifest())?;
        let profile = inference::review_profile(host.frame_paths())?;
        let gallery_revision = review::gallery_revision(port, &workspace)?;
        let result = store::create(port, &store::RunRequest {
            workspace: workspace.clone(),
            job_id: sourcebook_still_job_id(&run_id).map_err(queue_error)?,
            run_id: run_id.clone(),
            actor: request.actor.clone(),
            actor_verified: request.actor_verified,
            profile: store::Profile {
                model_generation: profile.generation,
                policy_revision: profile.policy_revision,
                index_watermark: gallery_revision.to_string(),
                gallery_revision,
            },
            selection_stamp,
        });
        match result {
            Err(error) if matches!(error.code, ErrorCode::OperationReused | ErrorCode::StoreConflict | ErrorCode::StoreSlow) => {
                recover(store::read_run(port, &workspace, &run_id)?.ok_or(error)?)?
            }
            result => result?,
        }
    };
    if run.phase == store::Phase::Running {
        workers.enqueue_sourcebook_still_analysis(&run.request.run_id).map_err(queue_error)?;
    }
    Ok(run)
}

fn status(host: &Host, request: &CommandRequest, workspace: &str) -> Result<Value, SbError> {
    let input: Status = parse(&request.input)?;
    let port = host.port();
    let run = match input.run_id {
        Some(id) => store::read_run(port, workspace, &id)?,
        None => store::latest_run(port, workspace, &request.actor, request.actor_verified)?,
    };
    let Some(run) = run.filter(|run| owned(run, request)) else {
        return Ok(json!({"run":null}));
    };
    let mut result = view(host, &run)?;
    if let Some(start) = input.start_position {
        let rows = store::list_items(port, workspace, &run.request.run_id, start, input.limit.unwrap_or(32))?;
        let end = start + rows.len() as u64;
        if rows.iter().enumerate().any(|(index, row)| row.position != start + index as u64)
            || (rows.is_empty() && start < run.manifest_len)
        {
            return Err(invalid_manifest());
        }
        result["items"] = json!(rows);
        result["next_position"] = json!((end < run.manifest_len).then_some(end));
    } else if input.limit.is_some() {
        return Err(SbError::invalid_input("Include a starting position when requesting still receipts."));
    }
    Ok(result)
}

fn control(host: &Host, request: &CommandRequest, workspace: String) -> Result<store::Run, SbError> {
    let input: Control = parse(&request.input)?;
    let workers = host.sourcebook_queue_workers().ok_or_else(queue_unavailable)?;
    let control_revision = input.expected_revision.checked_add(1).ok_or_else(review::conflict)?;
    let run = store::control(host.port(), &store::ControlRequest {
        workspace,
        run_id: input.run_id,
        expected_revision: input.expected_revision,
        actor: request.actor.clone(),
        actor_verified: request.actor_verified,
        operation_id: operation(request)?,
        action: input.action,
    })?;
    let id = &run.request.run_id;
    match input.action {
        store::Control::Pause => { workers.pause_sourcebook_still_analysis(id, control_revision).map_err(queue_error)?; }
        store::Control::Resume => {
            if run.phase == store::Phase::Running && !run.manifest_complete && run.manifest_len == 0
                && host.sourcebook_still_analysis_status(id).map_err(queue_error)?.is_none()
            {
                workers.enqueue_sourcebook_still_analysis(id).map_err(queue_error)?;
            }
            workers.resume_sourcebook_still_analysis(id, control_revision).map_err(queue_error)?;
        }
        store::Control::Cancel => { workers.cancel_sourcebook_still_analysis(id).map_err(queue_error)?; }
    }
    Ok(run)
}

fn view(host: &Host, run: &store::Run) -> Result<Value, SbError> {
    let manifest = read_manifest(run)?;
    let scope = match manifest.scope() {
        membership::StillScope::All => json!({"kind":"sourcebook"}),
        membership::StillScope::AcquisitionJobs { job_ids } => json!({"kind":"acquisition_jobs","job_ids":job_ids}),
    };
    let worker_state = host.sourcebook_still_analysis_status(&run.request.run_id).map_err(queue_error)?;
    let queued = worker_state.as_ref().and_then(|value| value["status"].as_str());
    let queue_held = worker_state.as_ref().and_then(|value| value["queue_held"].as_bool()) == Some(true);
    let parked = worker_state.as_ref().and_then(|value| value["paused"].as_bool()) == Some(true);
    let (state, actions, message): (&str, &[&str], Option<&str>) = match (run.phase, queued) {
        (store::Phase::Complete, _) => ("completed", &[], None),
        (store::Phase::Cancelled, _) => ("canceled", &[], None),
        (_, Some("canceled")) => (
            "held", &["cancel"], Some("The desktop job was canceled. Cancel this run to close its saved manifest."),
        ),
        (store::Phase::Paused, _) => ("paused", &["resume", "cancel"], None),
        (store::Phase::Running, None) if !run.manifest_complete && run.manifest_len == 0 => (
            "held", &["resume", "cancel"], Some("Resume to finish adding this run to the desktop queue."),
        ),
        (store::Phase::Running, Some("queued")) if parked => (
            "held", &["resume", "cancel"], Some("Resume to continue the paused desktop job."),
        ),
        (store::Phase::Running, Some("failed")) => (
            "held", &["resume", "cancel"], Some("Resume from the last saved item or cancel the run."),
        ),
        (store::Phase::Running, Some("succeeded")) => (
            "held", &["cancel"], Some("The desktop job stopped before the run recorded completion."),
        ),
        (store::Phase::Running, Some("queued" | "running")) if queue_held => (
            "held", &["pause", "cancel"], Some("Resume the desktop queue to continue this run."),
        ),
        (store::Phase::Running, Some("queued")) => ("queued", &["pause", "cancel"], None),
        (store::Phase::Running, Some(_)) if !run.manifest_complete => (
            "enumerating", &["pause", "cancel"], None,
        ),
        (store::Phase::Running, Some(_)) => ("running", &["pause", "cancel"], None),
        (store::Phase::Running, None) => (
            "held", &[], Some("The desktop queue is unavailable or has not acknowledged the run."),
        ),
    };
    Ok(json!({"run":{
        "run_id":run.request.run_id,"job_id":run.request.job_id,"state":state,"scope":scope,
        "manifest_complete":run.manifest_complete,"revision":run.revision,"actions":actions,"message":message,
        "counts":{
            "included":run.manifest_len,"settled":run.next_position,"analyzed":run.counts.analyzed,
            "reused":run.counts.reused,"unavailable":run.counts.unavailable,"changed":run.counts.changed,
            "unverified":run.counts.unverified,"failed":run.counts.failed
        }
    }}))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn moving() -> SbError {
        SbError::new(ErrorCode::NotReady, "moving")
    }

    #[test]
    fn sourcebook_still_step_holds_the_folder_move_guard() {
        let source = include_str!("sourcebook_stills.rs").replace("\r\n", "\n");
        let body = &source[source.find("\nfn step(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap()];
        let guard = body.find("let Some(_operation) = enter_step(|| host.enter_command(),").expect("guard held to the end");
        for work in ["membership::page(", "store::append_page(", "store::next_item(", "item_outcome(", "store::settle("] {
            assert!(guard < body.find(work).expect(work), "{work}");
        }
    }

    #[test]
    fn sourcebook_still_step_waits_for_a_folder_move() {
        let calls = Cell::new(0);
        let enter = |ready_at: u32| {
            calls.set(calls.get() + 1);
            if calls.get() < ready_at { Err(moving()) } else { Ok(calls.get()) }
        };
        assert_eq!(enter_step(|| enter(3), &|| false, Duration::ZERO).unwrap(), Some(3));
        calls.set(0);
        assert_eq!(enter_step(|| enter(9), &|| false, Duration::ZERO).unwrap(), None, "a long move leaves the run queued");
        assert_eq!(calls.get(), 4);
        calls.set(0);
        assert_eq!(enter_step(|| enter(9), &|| true, Duration::ZERO).unwrap(), None);
        assert_eq!(calls.get(), 1, "pause, cancel or shutdown ends the wait");
        let failed = enter_step(|| Err::<(), _>(SbError::new(ErrorCode::StoreRefused, "x")), &|| false, Duration::ZERO);
        assert_eq!(failed.unwrap_err().code, ErrorCode::StoreRefused);
    }
}
