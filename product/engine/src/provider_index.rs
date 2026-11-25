use super::*;

pub(super) fn require_ordered_source(
    paths: &AppPaths,
    receipt: &mut SubscriptionIndexReceipt,
    source_complete: bool,
    mut entries: Vec<(String, Option<String>, Option<i64>)>,
) -> Result<Vec<(String, Option<String>)>> {
    receipt.discovered = entries.len();
    receipt.source_complete = source_complete;
    receipt.held_items = entries
        .iter()
        .filter(|entry| entry.2.filter(|date| *date > 0).is_none())
        .map(|entry| HeldIndexItem {
            media_id: library::canonical_media_source(&entry.0)
                .map(|source| source.media_id)
                .unwrap_or_default(),
            url: entry.0.clone(),
            title: entry.1.clone(),
            reason: "Provider did not supply a publication date; newest-first position is unknown"
                .into(),
        })
        .collect();
    receipt.resolved_dates = entries.len() - receipt.held_items.len();
    receipt.ordering_complete = receipt.held_items.is_empty();
    if !source_complete {
        receipt.partial_reason = Some(receipt.partial_reason.clone().unwrap_or_else(|| "Source incomplete: provider enumeration failed or caller requested a limited sample".into()));
        receipt.publish(
            paths,
            "failed",
            "Source indexing is incomplete; no downloads queued",
        )?;
        return Err(EngineError::InstallFailed(
            receipt.partial_reason.clone().unwrap(),
        ));
    }
    receipt.partial_reason = (!receipt.ordering_complete).then(|| format!("{} items held because their publication dates are unknown; eligible dated items are ordered newest first",receipt.held_items.len()));
    entries.retain(|entry| entry.2.is_some_and(|date| date > 0));
    entries.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.0.cmp(&right.0)));
    let mut seen = HashSet::new();
    entries.retain(|entry| seen.insert(entry.0.clone()));
    receipt.eligible = entries.len();
    receipt.publish(
        paths,
        "ready",
        &format!("Complete source indexed; {} dated items ordered newest first, {} held for missing dates", receipt.eligible, receipt.held_items.len()),
    )?;
    Ok(entries
        .into_iter()
        .map(|(url, title, _)| (url, title))
        .collect())
}

#[cfg(not(feature = "surreal_only"))]
pub(super) fn enqueue_targets(
    paths: &AppPaths,
    targets: Vec<DownloadTarget>,
    output_dir: &str,
    browser_cookie_source: Option<String>,
    batch_id: &str,
    subscription_id: &str,
    source_title: &str,
    source_url: &str,
) -> Result<Vec<JobRow>> {
    enqueue_target_chunks(
        paths,
        targets,
        output_dir,
        browser_cookie_source,
        batch_id,
        subscription_id,
        source_title,
        source_url,
        MAX_DOWNLOAD_BATCH_URLS,
    )
}

#[cfg(not(feature = "surreal_only"))]
fn enqueue_target_chunks(
    paths: &AppPaths,
    targets: Vec<DownloadTarget>,
    output_dir: &str,
    browser_cookie_source: Option<String>,
    batch_id: &str,
    subscription_id: &str,
    source_title: &str,
    source_url: &str,
    chunk_size: usize,
) -> Result<Vec<JobRow>> {
    assert!((1..=MAX_DOWNLOAD_BATCH_URLS).contains(&chunk_size));
    let preset = resolve_download_preset(paths, None)?;
    let cohort = now_ms();
    let mut queued = Vec::new();
    for (chunk_index, chunk) in targets.chunks(chunk_size).enumerate() {
        if job_runner_shutdown_requested() {
            return Err(EngineError::JobInterruptedByShutdown);
        }
        if is_canceled(paths, batch_id)? {
            return Err(EngineError::InstallFailed("job canceled".into()));
        }
        queued.extend(enqueue_download_targets_batch_ordered(
            paths,
            chunk.to_vec(),
            None,
            Some(output_dir.into()),
            browser_cookie_source.is_some(),
            browser_cookie_source.clone(),
            &preset,
            Some(batch_id.into()),
            Some(subscription_id.into()),
            HashSet::new(),
            HashSet::new(),
            Some((source_title.into(), source_url.into())),
            Some(SubscriptionOrder {
                first_ordinal: (chunk_index * chunk_size + 1) as u64,
                batch_created_at_ms: cohort,
            }),
        )?);
    }
    Ok(queued)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "surreal_only"))]
    #[test]
    fn wp0341_provider_full_index_requires_coverage_dates_and_orders_beyond_old_caps() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("state"));
        db::ensure_schema(&paths).unwrap();
        let conn = db::write_context(&paths).unwrap();
        conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,track) VALUES('provider-parent','tiktok_subscription_refresh_v1','running',0,'{}',1,'','tiktok_recurring')", []).unwrap();
        drop(conn);
        let mut receipt =
            SubscriptionIndexReceipt::begin(&paths, "provider-parent", "subscription", None, false)
                .unwrap();
        let entries = (0..1701)
            .map(|number| {
                (
                    format!("https://www.tiktok.com/@fixture/video/{number}"),
                    Some(format!("Video {number}")),
                    Some(number + 1),
                )
            })
            .collect::<Vec<_>>();
        let ordered = require_ordered_source(&paths, &mut receipt, true, entries.clone()).unwrap();
        assert_eq!(ordered.len(), 1701);
        assert!(ordered[0].0.ends_with("/1700"));
        assert!(ordered[1700].0.ends_with("/0"));
        assert!(receipt.source_complete && receipt.ordering_complete);
        assert!(require_ordered_source(&paths, &mut receipt, false, entries).is_err());
        assert!(!receipt.source_complete);
        assert_eq!(receipt.queued, 0);
        assert!(require_ordered_source(
            &paths,
            &mut receipt,
            true,
            vec![("https://example.com/missing-date".into(), None, None)]
        )
        .unwrap()
        .is_empty());
        assert_eq!(receipt.held_items.len(), 1);
        assert!(receipt.held_items[0].reason.contains("publication date"));
        assert!(!receipt.ordering_complete);
        let mixed = require_ordered_source(
            &paths,
            &mut receipt,
            true,
            vec![
                ("https://example.com/old".into(), None, Some(10)),
                ("https://example.com/unknown".into(), None, None),
                ("https://example.com/new".into(), None, Some(30)),
                ("https://example.com/nonpositive".into(), None, Some(0)),
            ],
        )
        .unwrap();
        assert_eq!(
            mixed
                .iter()
                .map(|entry| entry.0.as_str())
                .collect::<Vec<_>>(),
            vec!["https://example.com/new", "https://example.com/old"]
        );
        assert_eq!(receipt.held_items.len(), 2);
        assert!(receipt.source_complete && !receipt.ordering_complete);
    }
    #[cfg(not(feature = "surreal_only"))]
    #[test]
    fn wp0341_provider_chunked_publication_keeps_global_order_and_parent_barrier_without_target_io()
    {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("state"));
        db::ensure_schema(&paths).unwrap();
        let conn = db::write_context(&paths).unwrap();
        conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,track) VALUES('parent','tiktok_subscription_refresh_v1','running',0,'{}',1,'','tiktok_recurring')", []).unwrap();
        drop(conn);
        let output = directory.path().join("unavailable-target");
        let targets = (0..5)
            .map(|number| DownloadTarget {
                provider: DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP,
                url: format!(
                    "https://www.tiktok.com/@fixture/video/{}",
                    7777770000000000000_u64 + number
                ),
                canonical_source_url: None,
            })
            .collect();
        let queued = enqueue_target_chunks(
            &paths,
            targets,
            output.to_str().unwrap(),
            None,
            "parent",
            "subscription",
            "Fixture",
            "https://www.tiktok.com/@fixture",
            2,
        )
        .unwrap();
        assert_eq!(queued.len(), 5);
        let mut cohorts = HashSet::new();
        for (index, child) in queued.iter().enumerate() {
            let params: serde_json::Value = serde_json::from_str(&child.params_json).unwrap();
            assert_eq!(
                params["subscription_order"].as_u64(),
                Some(index as u64 + 1)
            );
            cohorts.insert(params["subscription_batch_created_at_ms"].as_i64().unwrap());
            assert_eq!(child.batch_id.as_deref(), Some("parent"));
            assert_eq!(child.track, "tiktok_recurring");
        }
        assert_eq!(cohorts.len(), 1);
        assert!(
            !output.exists(),
            "indexing/publication must not create the download target"
        );
    }
}
