use super::*;

pub fn latest_subscription_index_status(
    paths: &AppPaths,
    subscription_id: &str,
) -> Result<Option<SubscriptionIndexReceipt>> {
    let job_id = {
        let conn = db::open_readonly(paths)?;
        conn.query_row("SELECT id FROM job WHERE type IN ('youtube_subscription_refresh_v1','instagram_subscription_refresh_v1','tiktok_subscription_refresh_v1') AND CASE WHEN json_valid(params_json) THEN json_extract(params_json,'$.subscription_id') END=?1 ORDER BY created_at_ms DESC,id DESC LIMIT 1",[subscription_id],|row|row.get::<_,String>(0)).optional()?
    };
    job_id
        .map(|id| subscription_index_status(paths, &id))
        .transpose()
        .map(Option::flatten)
}

pub fn subscription_index_status(
    paths: &AppPaths,
    job_id: &str,
) -> Result<Option<SubscriptionIndexReceipt>> {
    if job_id.is_empty()
        || !job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(EngineError::InstallFailed(
            "invalid subscription index job ID".into(),
        ));
    }
    let path = paths
        .job_artifacts_dir(job_id)
        .join("subscription_index.json");
    match std::fs::read(path) {
        Ok(bytes) => {
            let receipt: SubscriptionIndexReceipt = serde_json::from_slice(&bytes)?;
            let conn = db::open_readonly(paths)?;
            let actual: Option<(i64, Option<i64>)> = conn.query_row(
                "SELECT attempt_no,started_at_ms FROM job WHERE id=?1 AND type IN ('youtube_subscription_refresh_v1','instagram_subscription_refresh_v1','tiktok_subscription_refresh_v1')",
                [job_id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
            Ok((actual == Some((receipt.attempt_no, receipt.started_at_ms))
                && receipt.job_id == job_id)
                .then_some(receipt))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn check_current(paths: &AppPaths, job_id: &str) -> Result<()> {
    if job_runner_shutdown_requested() {
        return Err(EngineError::JobInterruptedByShutdown);
    }
    if is_canceled(paths, job_id)? {
        return Err(yt_dlp_cancellation_error(false));
    }
    Ok(())
}

pub(super) fn cached_publication_dates(
    paths: &AppPaths,
    videos: &[IndexedVideo],
) -> Result<HashMap<String, i64>> {
    let mut dates = HashMap::new();
    for chunk in videos.chunks(300) {
        let ids = chunk
            .iter()
            .map(|video| video.source.media_id.as_str())
            .collect::<Vec<_>>();
        let ids_json = serde_json::to_string(&ids)?;
        let conn = db::open_readonly(paths)?;
        let mut statement = conn.prepare("SELECT media_id,published_at_ms FROM media_provider_metadata \
            WHERE service='youtube' AND media_id IN (SELECT value FROM json_each(?1)) \
            AND source_operation IN ('single_download','subscription_date_resolution') AND published_at_ms>0")?;
        for row in statement.query_map([&ids_json], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (id, date) = row?;
            dates.insert(id, date);
        }
        drop(statement);
        // Flat enumeration can replace the current operation label while retaining a prior
        // exact timestamp. Recover its accepted typed observation instead of trusting an
        // approximate flat timestamp or forcing an unnecessary player request.
        let mut observations = conn.prepare(
            "SELECT media_id,json_extract(payload_json,'$.published_at_ms') \
            FROM media_provider_metadata_observation WHERE service='youtube' \
            AND media_id IN (SELECT value FROM json_each(?1)) AND accepted=1 \
            AND source_operation IN ('single_download','subscription_date_resolution') \
            AND json_valid(payload_json) AND json_extract(payload_json,'$.published_at_ms')>0 \
            ORDER BY media_id,observed_at_ms DESC,observation_id DESC",
        )?;
        for row in observations.query_map([&ids_json], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (id, date) = row?;
            dates.entry(id).or_insert(date);
        }
    }
    Ok(dates)
}

pub(super) fn record_discoveries(context: &IndexContext<'_>, videos: &[IndexedVideo]) -> Result<()> {
    for chunk in videos.chunks(16) {
        check_current(context.paths, context.job_id)?;
        let mut conn = db::write_context(context.paths)?;
        let tx = conn.transaction()?;
        for video in chunk {
            library::record_provider_subscription_discovery_conn(
                &tx,
                &video.source,
                &video.url,
                &context.sub.id,
                &context.sub.source_url,
                &context.sub.title,
                video.title.as_deref(),
                video.published_at_ms,
            )?;
        }
        tx.commit()?;
    }
    Ok(())
}

pub(super) fn record_lookup_failure(context: &IndexContext<'_>, url: &str, error: &EngineError) {
    if matches!(error, EngineError::JobInterruptedByShutdown) {
        return;
    }
    let policy = youtube_launch_policy_contexts()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(context.job_id)
        .cloned();
    if let Some(policy) = policy {
        let incident = job_incident_id(context.job_id);
        let text = error.to_string();
        let observation = youtube_protection::RecordDownloaderOutcome {
            provider: youtube_protection::PROVIDER_YOUTUBE,
            operation: youtube_protection::POLICY_STATE_OPERATION,
            canonical_target: url,
            auth_fingerprint: &policy.auth_fingerprint,
            runtime_epoch: &policy.runtime_epoch,
            baseline: &policy.baseline,
            effective: &policy.effective,
            outcome: youtube_protection::classify_youtube_outcome(Some(&text)),
            error_text: Some(&text),
            incident_id: incident.as_deref(),
            lease_owner_job_id: Some(context.job_id),
            duration_ms: None,
            occurred_at_ms: now_ms(),
        };
        let _ = youtube_protection::record_outcome(context.paths, observation);
    }
    if let Some(auth_key) = context.auth_key {
        if is_youtube_saved_cookie_rejection(url, &error.to_string())
            && register_youtube_auth_suspicion(context.paths, auth_key, &context.sub.id)
        {
            let _ = record_youtube_auth_block(
                context.paths,
                auth_key.to_string(),
                "saved YouTube cookies were rejected during publication-date resolution".into(),
                Some(url.into()),
                Some(context.job_id.into()),
            );
        }
    }
}

pub(in crate::jobs) fn prepare_and_enqueue(
    context: IndexContext<'_>,
    expansion: FlatPlaylistExpansion,
    receipt: &mut SubscriptionIndexReceipt,
) -> Result<IndexOutcome> {
    check_current(context.paths, context.job_id)?;
    receipt.discovered = expansion.entries.len();
    receipt.source_title = expansion.source_title;
    receipt.source_complete = expansion.source_complete;
    let coverage_error = expansion.coverage_error;
    if let Some(error) = coverage_error.as_ref() {
        receipt.partial_reason = Some(format!("Source index is incomplete: {error}"));
    }
    if !receipt.source_complete && receipt.partial_reason.is_none() {
        receipt.partial_reason=Some(format!("Source enumeration was incomplete ({} unreadable entries); full indexing is required before downloads", expansion.unreadable_entries));
    }
    let mut seen = HashSet::new();
    let mut videos = expansion
        .entries
        .into_iter()
        .filter_map(|(url, title)| {
            let source = library::canonical_media_source(&url)?;
            (source.service == "youtube" && seen.insert(source.media_id.clone())).then_some(
                IndexedVideo {
                    source,
                    url,
                    title,
                    published_at_ms: None,
                },
            )
        })
        .collect::<Vec<_>>();
    let dates = cached_publication_dates(context.paths, &videos)?;
    for video in &mut videos {
        video.published_at_ms = dates.get(&video.source.media_id).copied();
    }
    record_discoveries(&context, &videos)?;
    if !receipt.source_complete {
        receipt.publish(
            context.paths,
            "complete",
            "Partial index saved; no downloads started. A full source index is still required",
        )?;
        return Ok(IndexOutcome {
            upstream: receipt.discovered as i64,
            new_found: 0,
            queued: 0,
            complete: false,
            canary_followup: receipt.canary_only
                && receipt.requested_limit.is_none()
                && coverage_error.is_none(),
        });
    }
    let mut eligible = Vec::new();
    let mut present = HashSet::new();
    for chunk in videos.chunks(1500) {
        check_current(context.paths, context.job_id)?;
        let urls = chunk
            .iter()
            .map(|video| video.url.clone())
            .collect::<Vec<_>>();
        let rows = library::preflight_download_urls_cancellable(
            context.paths,
            &urls,
            None,
            job_runner_shutdown_requested,
        )?;
        for (video, row) in chunk.iter().zip(rows) {
            match row.status.as_str() {
                "present" => {
                    if !context.archived.contains(&video.source.media_id) {
                        present.insert(video.source.media_id.clone());
                    }
                }
                "ready" | "missing" => eligible.push(video.clone()),
                "storage_unreachable" | "storage_slow" => receipt.held_items.push(HeldIndexItem {
                    media_id: video.source.media_id.clone(),
                    url: video.url.clone(),
                    title: video.title.clone(),
                    reason:
                        "Existing media storage cannot be verified; no duplicate transfer started"
                            .into(),
                }),
                _ => {}
            }
        }
    }
    if !present.is_empty() {
        subscriptions::merge_youtube_archive_members(context.paths, &context.sub.id, &present)?;
    }
    receipt.eligible = eligible.len();
    receipt.resolved_dates = eligible
        .iter()
        .filter(|video| video.published_at_ms.is_some())
        .count();
    receipt.publish(
        context.paths,
        "resolving_dates",
        &format!(
            "Resolving publication dates for {} new videos before downloads start",
            receipt.eligible
        ),
    )?;
    let initial_held = receipt.held_items.clone();
    let unknown = eligible
        .iter()
        .filter(|video| video.published_at_ms.is_none())
        .cloned()
        .collect::<Vec<_>>();
    let mut resolutions = HashMap::new();
    if let Some(first) = unknown.first() {
        let mut lookup = metadata::DateLookup::new(&context, &first.url)?;
        if let Some(counters) = INDEX_COUNTS.get() {
            counters
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(
                    index_key(context.paths, context.job_id),
                    (0, Instant::now() - Duration::from_secs(1)),
                );
        }
        for chunk in unknown.chunks(metadata::METADATA_BATCH_SIZE) {
            let batch = lookup.resolve_batch(&context, chunk)?;
            receipt.resolved_dates += batch
                .values()
                .filter(|value| matches!(value, DateResolution::Known(_)))
                .count();
            for video in chunk {
                if let Some(DateResolution::Held(reason)) = batch.get(&video.source.media_id) {
                    receipt.held_items.push(HeldIndexItem {
                        media_id: video.source.media_id.clone(),
                        url: video.url.clone(),
                        title: video.title.clone(),
                        reason: reason.clone(),
                    });
                }
            }
            resolutions.extend(batch);
            receipt.publish(
                context.paths,
                "resolving_dates",
                &format!(
                    "Publication dates: {}/{} known; {} held",
                    receipt.resolved_dates,
                    receipt.eligible,
                    receipt.held_items.len()
                ),
            )?;
        }
    }
    let (dated, date_held) = resolve_dates(
        eligible,
        |video| {
            check_current(context.paths, context.job_id)?;
            resolutions.remove(&video.source.media_id).ok_or_else(|| {
                EngineError::InstallFailed(
                    "publication-date batch omitted an expected identity".into(),
                )
            })
        },
        |resolved, held| {
            receipt.resolved_dates = resolved;
            let processed = resolved + held.len();
            if processed % 16 != 0 && processed != receipt.eligible {
                return Ok(());
            }
            receipt.held_items = initial_held
                .iter()
                .cloned()
                .chain(held.iter().cloned())
                .collect();
            receipt.publish(
                context.paths,
                "resolving_dates",
                &format!(
                    "Publication dates: {resolved}/{} known; {} held",
                    receipt.eligible,
                    receipt.held_items.len()
                ),
            )
        },
    )?;
    receipt.held_items = initial_held.into_iter().chain(date_held).collect();
    receipt.ordering_complete = receipt.held_items.is_empty();
    if !receipt.ordering_complete {
        receipt.partial_reason = Some(format!(
            "{} videos remain held for metadata or storage verification",
            receipt.held_items.len()
        ));
    }
    for chunk in dated.chunks(16) {
        let mut conn = db::write_context(context.paths)?;
        let tx = conn.transaction()?;
        for dated in chunk {
            tx.execute("UPDATE provider_subscription_item SET published_at_ms=?1,updated_at_ms=?2 WHERE service='youtube' AND subscription_id=?3 AND media_id=?4",
            params![dated.published_at_ms,now_ms(),context.sub.id,dated.video.source.media_id])?;
        }
        tx.commit()?;
    }
    for chunk in receipt.held_items.chunks(16) {
        let mut conn = db::write_context(context.paths)?;
        let tx = conn.transaction()?;
        for held in chunk {
            tx.execute("UPDATE provider_subscription_item SET state=CASE WHEN state IN ('queued','materialized') THEN state ELSE 'held' END,updated_at_ms=?1 WHERE service='youtube' AND subscription_id=?2 AND media_id=?3",
            params![now_ms(),context.sub.id,held.media_id])?;
        }
        tx.commit()?;
    }
    receipt.publish(
        context.paths,
        "ready",
        &format!(
            "Source indexed; {} videos ordered newest first; {} held",
            dated.len(),
            receipt.held_items.len()
        ),
    )?;
    let batch_created_at_ms = now_ms();
    for (chunk_index, chunk) in dated.chunks(MAX_DOWNLOAD_BATCH_URLS).enumerate() {
        check_current(context.paths, context.job_id)?;
        let urls = chunk
            .iter()
            .map(|dated| dated.video.url.clone())
            .collect::<Vec<_>>();
        let titles = chunk
            .iter()
            .filter_map(|dated| {
                dated
                    .video
                    .title
                    .as_ref()
                    .map(|title| (dated.video.url.clone(), title.clone()))
            })
            .collect::<HashMap<_, _>>();
        let queued = enqueue_download_direct_url_batch_ordered_with_subscription(
            context.paths,
            urls,
            Some(DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP.into()),
            context.auth_cookie.map(str::to_string),
            Some(context.output_dir.to_string_lossy().into_owned()),
            Some(context.use_browser_cookies),
            context.browser_source.map(str::to_string),
            context
                .params
                .preset_id
                .clone()
                .or_else(|| context.sub.preset_id.clone()),
            Some(context.job_id.into()),
            Some(context.sub.id.clone()),
            Vec::new(),
            Vec::new(),
            Some(SubscriptionOrder {
                first_ordinal: (chunk_index * MAX_DOWNLOAD_BATCH_URLS + 1) as u64,
                batch_created_at_ms,
            }),
        )?;
        stamp_job_target_titles_by_url(context.paths, &queued, &titles);
        for jobs in queued.chunks(16) {
            let mut conn = db::write_context(context.paths)?;
            let tx = conn.transaction()?;
            for job in jobs {
                let params: DownloadDirectUrlParams = serde_json::from_str(&job.params_json)?;
                if let Some(source) = library::canonical_media_source(&params.url) {
                    tx.execute("UPDATE provider_subscription_item SET state='queued',job_id=?1,queued_at_ms=?2,updated_at_ms=?2 WHERE service='youtube' AND subscription_id=?3 AND media_id=?4 AND state<>'materialized'",params![job.id,now_ms(),context.sub.id,source.media_id])?;
                }
            }
            tx.commit()?;
        }
        receipt.queued += queued.len();
        receipt.publish(
            context.paths,
            "queueing",
            &format!(
                "Queued {} newest-first downloads; publication waits for indexing to finish",
                receipt.queued
            ),
        )?;
    }
    receipt.publish(
        context.paths,
        "complete",
        &format!(
            "Queued {} downloads; {} held. Source coverage: {}",
            receipt.queued,
            receipt.held_items.len(),
            if receipt.source_complete {
                "complete"
            } else {
                "partial"
            }
        ),
    )?;
    Ok(IndexOutcome {
        upstream: receipt.discovered as i64,
        new_found: receipt.eligible as i64,
        queued: receipt.queued as i64,
        complete: receipt.source_complete && receipt.ordering_complete,
        canary_followup: false,
    })
}
