use crate::{CommandRequest, ErrorCode, Host, ProfileKind, SbError, Surface};
use serde_json::{json, Value};
use std::sync::{Arc, Weak};
use voxvulgi_engine::{sourcebook_videos as videos, surreal_trial_workers::SurrealTrialWorkers};
use voxvulgi_kernel::{fetch::FetchPort, store_ext::read_at};
use voxvulgi_toolbox::budget;

impl Host {
    pub fn bind_video_workers(&self, workers: &Arc<SurrealTrialWorkers>) {
        let _ = self.video_workers.set(Arc::downgrade(workers));
    }

    pub fn sourcebook_queue_workers(&self) -> Option<Arc<SurrealTrialWorkers>> {
        self.video_workers.get().and_then(Weak::upgrade)
    }

    pub fn sourcebook_still_analysis_status(&self, run_id: &str) -> Result<Option<Value>, String> {
        self.store.sourcebook_still_analysis_status(run_id)
    }
}

fn unavailable(message: impl Into<String>) -> SbError { SbError::new(ErrorCode::NotReady, message) }

fn permitted(host: &Host) -> Result<(), SbError> {
    crate::fetch::read_ready(host)?;
    if host.fetch_paused() != Some(false) || (!host.profile.isolated() && host.fetch_live_enabled() != Some(true)) {
        return Err(SbError::new(ErrorCode::NotPermitted, "Sourcebook fetching is paused or live access is off."));
    }
    Ok(())
}

pub(crate) fn dispatch(host: &Host, request: &CommandRequest, input: &Value) -> Result<Value, SbError> {
    let window = request.surface == Surface::Window;
    if request.command == voxvulgi_toolbox::QUEUE_VIDEO {
        return queue(host, input, request, window);
    }
    if input.get("page").is_some_and(|p| p != 1) {
        return Err(SbError::invalid_input("Video search returns only one page of up to 20 results."));
    }
    let fixture = input.get("fixture_url").and_then(Value::as_str);
    let site = match host.profile {
        ProfileKind::Headless => fixture.and_then(voxvulgi_subjects::profile::site_key)
            .ok_or_else(|| SbError::invalid_input("An isolated search requires a fixture URL."))?,
        ProfileKind::Installed if input.get("fixture_url").is_none() => "www.youtube.com".to_owned(),
        _ => return Err(unavailable("Video search is unavailable for this profile or endpoint.")),
    };
    let mut answer = voxvulgi_toolbox::search::run(host.port(), input, &request.actor, request.actor_verified,
        window, "youtube", &site, &crate::new_uuid(), || {
        if let Err(e) = permitted(host) { return (0, Err(e)); }
        let limit = input["limit"].as_u64().unwrap_or(20) as usize;
        let cancel = || request.cancel.is_cancelled() || host.fetch_paused() != Some(false)
            || (!host.profile.isolated() && host.fetch_live_enabled() != Some(true));
        if cancel() { return (0, Err(SbError::new(ErrorCode::Cancelled, "Search cancelled."))); }
        let client = host.fetch.fetcher.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let Some(client) = client else { return (0, Err(unavailable("Sourcebook fetching unavailable."))); };
        if let Some(url) = fixture {
            let page = client.read_page(url, 5000, &cancel);
            return (page.requests, page.result.map_err(|_| unavailable("Video fixture request failed."))
                .and_then(|reply| videos::fixture(&reply.body, limit).map_err(unavailable)));
        }
        let query = input["query"].as_str().unwrap_or_default();
        client.video_search(&cancel, || {
            let (sent, status, result) = videos::search(&host.paths, query, limit, &cancel);
            (sent, status, result.map_err(unavailable))
        })
    })?;
    if let Some(rows) = answer["results"].as_array_mut() {
        videos::mark_held(&host.store, &host.paths, rows).map_err(unavailable)?;
    }
    Ok(answer)
}

fn queue(host: &Host, input: &Value, request: &CommandRequest, window: bool) -> Result<Value, SbError> {
    permitted(host)?;
    let workers = host.sourcebook_queue_workers()
        .ok_or_else(|| unavailable("Video queue workers are unavailable."))?;
    let caller = budget::Caller::of(&request.actor, request.actor_verified, window)?;
    let subject_id = voxvulgi_subjects::subject_id_input(input, "subject_id")?;
    if !voxvulgi_subjects::reads::subject_row(host.port(), &subject_id)?.is_some_and(|row| row.is_active()) {
        return Err(SbError::new(ErrorCode::NotFound, "Choose an active subject."));
    }
    let url = input["url"].as_str().filter(|url| videos::valid_url(url))
        .ok_or_else(|| SbError::invalid_input("Choose the exact URL of a video search result."))?;
    let now = budget::clock::now_ms();
    let found: Vec<Value> = read_at(host.port(), "SELECT at_ms FROM sb_search WHERE provider = 'youtube'
        AND at_ms > $since AND at_ms <= $now AND results.*.url CONTAINS $url LIMIT 1;",
        json!({"url":url,"since":now - 604_800_000,"now":now}), 0)?;
    if found.is_empty() {
        return Err(SbError::invalid_input("Search for this video again before queuing it."));
    }
    let day = budget::utc_day(now);
    let reserved = (!window).then(|| budget::reserve(host.port(), &caller.added_by, caller.verified,
        budget::VIDEOS_QUEUED, budget::VIDEOS_QUEUED_A_DAY, budget::MAX_IN_FLIGHT, now)).transpose()?;
    let video = videos::VideoRequest {
        day_key: reserved.as_ref().map(|_| budget::day_key(&caller.added_by, caller.verified, day)),
        actor: caller.added_by, verified: caller.verified, day, limit_count: budget::VIDEOS_QUEUED_A_DAY,
        subject_id, url: url.into(), operation_id: request.operation_id.clone().unwrap_or_default(),
    };
    let job = workers.enqueue_sourcebook_video(&host.paths, &video).map_err(|e| {
        if e.contains("toolbox video budget exhausted") {
            budget::too_many(budget::VIDEOS_QUEUED, budget::VIDEOS_QUEUED_A_DAY, now)
        } else { unavailable(e) }
    })?;
    if let Some(hold) = reserved { hold.counted(); }
    Ok(json!({"job_id":job, "subject_id":video.subject_id, "url":url}))
}
