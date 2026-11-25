use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    jobs::{
        add_job_track_status_total, configured_job_track_limit, surreal_youtube_auth_fingerprint,
        JobTrack, JobTrackRuntimeRow, JobTrackStatusTotals, JobTracksRuntimeSnapshot,
        YoutubeSharedGateSnapshot,
    },
    paths::AppPaths,
    surreal_trial::SurrealTrial,
    surreal_trial_providers::Provider,
    tools, youtube_protection,
};

const RUNTIME_SNAPSHOT: &str = r#"
BEGIN TRANSACTION;
LET $counts = SELECT track, status, count() AS total FROM job GROUP BY track, status;
LET $meta = SELECT key, value FROM meta WHERE key IN $keys;
LET $enrolled = IF $workers {
    SELECT target.track AS track,
        target.lane = 'single' AND priority.attempt_no = attempt_no
            AND target.track IN ['youtube_single', 'other_video'] AS selected,
        count() AS total
    FROM (
        SELECT attempt_no, type::record('job', job_id).* AS target,
            type::record('job_selected_download', job_id).* AS priority
        FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue
        WHERE dispatch_queue='standard'
    )
    WHERE target.status = 'queued' AND target.attempt_no = attempt_no
    GROUP BY track, selected
} ELSE { [] };
RETURN {counts: $counts, meta: $meta, enrolled: $enrolled};
COMMIT TRANSACTION;
"#;

/// The cooldown of this credential in any runtime epoch, else the state of the current epoch.
const YOUTUBE_POLICY: &str = r#"
SELECT mode, entered_at_ms, cooldown_failed_probe_count, mode = 'cooldown' AS cooling,
    next_eligible_probe_at_ms ?? ((last_evidence_at_ms ?? entered_at_ms ?? 0) + 3600000) AS due
FROM downloader_policy_state WHERE provider = 'youtube' AND operation = $operation
    AND auth_fingerprint = string::slice($fingerprint, 1)
    AND (mode = 'cooldown' OR runtime_epoch = string::slice($epoch, 1))
ORDER BY cooling DESC, due DESC LIMIT 1;
"#;

#[derive(Deserialize)]
struct Count {
    track: Option<String>,
    status: String,
    total: u64,
}

#[derive(Deserialize)]
struct Meta {
    key: String,
    value: String,
}

#[derive(Deserialize)]
struct Enrolled {
    track: Option<String>,
    selected: bool,
    total: u64,
}

#[derive(Deserialize)]
struct RuntimeSnapshot {
    counts: Vec<Count>,
    meta: Vec<Meta>,
    enrolled: Vec<Enrolled>,
}

#[derive(Deserialize)]
struct YoutubePolicy {
    mode: String,
    entered_at_ms: Option<i64>,
    cooldown_failed_probe_count: Option<u32>,
    due: Option<i64>,
}

impl SurrealTrial {
    pub fn desktop_jobs_track_runtime(
        &self,
        paths: &AppPaths,
        providers_enabled: bool,
        direct_video_enabled: bool,
    ) -> Result<JobTracksRuntimeSnapshot, String> {
        let keys = JobTrack::ALL
            .into_iter()
            .map(JobTrack::meta_key)
            .chain([
                "jobs_queue_paused",
                "jobs_recurring_paused",
                "surreal_desktop_dispatch_allowed",
                "trial_worker_paused",
            ])
            .collect::<Vec<_>>();
        let rows = self.query(
            RUNTIME_SNAPSHOT,
            json!({
                "keys":keys,"workers":providers_enabled || direct_video_enabled
            }),
        )?;
        let row = rows
            .into_iter()
            .find(Value::is_object)
            .ok_or("Missing native Jobs runtime snapshot")?;
        let snapshot: RuntimeSnapshot = serde_json::from_value(row)
            .map_err(|error| format!("Invalid native Jobs runtime snapshot: {error}"))?;
        let meta = snapshot
            .meta
            .iter()
            .map(|row| (row.key.as_str(), row.value.as_str()))
            .collect::<HashMap<_, _>>();
        let global_paused = meta.get("jobs_queue_paused") == Some(&"1");
        let recurring_paused = meta.get("jobs_recurring_paused") == Some(&"1");
        let dispatch_blocked = meta.get("surreal_desktop_dispatch_allowed") != Some(&"1")
            || meta.get("trial_worker_paused") == Some(&"1");
        let youtube_gate = self.desktop_youtube_gate(paths, providers_enabled, dispatch_blocked)?;
        let copied_youtube_ready = providers_enabled && !dispatch_blocked && !global_paused && !recurring_paused
            && (self.desktop_copied_recurring_candidate_available(paths)?
                || self.desktop_legacy_refresh_candidate_available(paths)?);
        let refresh_index_hold = if providers_enabled && !dispatch_blocked && !global_paused
            && !recurring_paused && !copied_youtube_ready
            && !self.trial_youtube_publication_cache_ready().unwrap_or(false) {
            self.query(
                "SELECT VALUE job_id FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue
                 WHERE dispatch_queue='copied_refresh' AND type::record('job', job_id).status='queued' LIMIT 1;",
                json!({}),
            )?.first().and_then(Value::as_array).is_some_and(|rows| !rows.is_empty())
        } else { false };
        let provider_waits = self.provider_waits(crate::surreal_trial_work_store::now_ms())?;
        let mut totals = HashMap::<JobTrack, JobTrackStatusTotals>::new();
        let mut unclassified = JobTrackStatusTotals::default();
        for row in snapshot.counts {
            let counts = match row.track.as_deref().and_then(JobTrack::from_str) {
                Some(track) => totals.entry(track).or_default(),
                None => &mut unclassified,
            };
            add_job_track_status_total(counts, &row.status, row.total);
        }
        let mut enrollment = HashMap::<JobTrack, (u64, bool)>::new();
        for row in snapshot.enrolled {
            if let Some(track) = row.track.as_deref().and_then(JobTrack::from_str) {
                let (total, selected) = enrollment.entry(track).or_default();
                *total += row.total;
                *selected |= row.selected;
            }
        }
        if copied_youtube_ready { enrollment.entry(JobTrack::YoutubeRecurring).or_default().0 += 1; }
        let tracks = JobTrack::ALL
            .into_iter()
            .map(|track| {
                use JobTrack::*;
                let configured_budget =
                    configured_job_track_limit(track, meta.get(track.meta_key()).copied());
                let worker_enabled = match track {
                    YoutubeSingle | YoutubeRecurring | InstagramSingle | InstagramRecurring
                    | TiktokSingle | TiktokRecurring => providers_enabled,
                    OtherVideo => direct_video_enabled,
                    ImageArchive => providers_enabled || direct_video_enabled,
                    Localization => providers_enabled,
                };
                let (enrolled, selected) = enrollment.remove(&track).unwrap_or_default();
                let recurring = matches!(
                    track,
                    YoutubeRecurring | InstagramRecurring | TiktokRecurring
                );
                let global_hold = dispatch_blocked || (global_paused && !selected);
                let paused = global_hold || (recurring && recurring_paused);
                let counts = totals.remove(&track).unwrap_or_default();
                let provider_wait = provider_waits.iter()
                    .find(|(provider, _)| matches!((provider, track),
                        (Provider::Instagram, InstagramSingle | InstagramRecurring)
                        | (Provider::Tiktok, TiktokSingle | TiktokRecurring)))
                    .map(|(_, due)| *due);
                let hold_reason = if !worker_enabled {
                    Some("worker_unavailable")
                } else if global_hold {
                    Some("queue_paused")
                } else if recurring && recurring_paused {
                    Some("recurring_paused")
                } else if matches!(track, YoutubeSingle | YoutubeRecurring) {
                    youtube_gate.hold_reason.as_deref()
                } else {
                    provider_wait.map(|_| "provider_cooldown")
                }
                .or_else(|| {
                    (counts.queued > 0 && enrolled == 0).then_some(if track == YoutubeRecurring && refresh_index_hold {
                        "youtube_publication_index_preparing"
                    } else if track == YoutubeRecurring {
                        "copied_queue_waiting_on_source_or_session"
                    } else { "queued_jobs_require_native_enrollment" })
                });
                JobTrackRuntimeRow {
                    track,
                    configured_budget,
                    // The desktop workers run up to the stored budget of each track, read live.
                    effective_budget: if worker_enabled && hold_reason.is_none() { configured_budget } else { 0 },
                    paused,
                    hold_reason: hold_reason.map(str::to_owned),
                    next_eligible_at_ms: provider_wait,
                    queued: counts.queued,
                    running: counts.running,
                    succeeded: counts.succeeded,
                    failed: counts.failed,
                    canceled: counts.canceled,
                    total: counts.total,
                }
            })
            .collect();
        Ok(JobTracksRuntimeSnapshot {
            tracks,
            unclassified,
            youtube_gate,
            provider_file_identity_diagnostics: providers_enabled
                .then(|| tools::provider_file_identity_diagnostics(paths)),
        })
    }

    fn desktop_youtube_gate(
        &self,
        paths: &AppPaths,
        providers_enabled: bool,
        dispatch_blocked: bool,
    ) -> Result<YoutubeSharedGateSnapshot, String> {
        let mut gate = YoutubeSharedGateSnapshot {
            state: "held".into(),
            next_eligible_at_ms: None,
            hold_reason: Some("worker_unavailable".into()),
            mode: None,
            cooldown_attempt: 0,
            entered_at_ms: None,
        };
        if !providers_enabled {
            return Ok(gate);
        }
        let Ok(fingerprint) = surreal_youtube_auth_fingerprint(paths) else {
            gate.hold_reason = Some("youtube_auth_profile_unreadable".into());
            return Ok(gate);
        };
        let runtime = youtube_protection::runtime_identity_for_paths(paths);
        let rows = self.query(
            YOUTUBE_POLICY,
            json!({
                "operation":youtube_protection::POLICY_STATE_OPERATION,
                "fingerprint":format!("~{fingerprint}"),"epoch":format!("~{}",runtime.epoch)
            }),
        )?;
        let rows: Vec<YoutubePolicy> = super::decode_rows(rows, "native YouTube policies")?;
        if let Some(policy) = rows.into_iter().next() {
            if policy.mode == "cooldown" {
                gate.hold_reason = Some("adaptive_youtube_cooldown".into());
                gate.next_eligible_at_ms = policy.due;
                gate.cooldown_attempt = policy
                    .cooldown_failed_probe_count
                    .unwrap_or(0)
                    .saturating_add(1);
            }
            gate.mode = Some(policy.mode);
            gate.entered_at_ms = policy.entered_at_ms;
        }
        if gate.mode.as_deref() != Some("cooldown") {
            let hold = if dispatch_blocked {
                Some("queue_paused")
            } else if crate::provider_start_gate::provider_startup_pending(paths, Provider::Youtube) {
                Some("youtube_startup_verification")
            } else if !runtime.yt_dlp_available || !runtime.provider_installed {
                Some("youtube_po_provider_unavailable")
            } else {
                None
            };
            gate.hold_reason = hold.map(str::to_owned);
            if hold.is_none() {
                gate.state = "ready".into();
            }
        }
        Ok(gate)
    }
}
