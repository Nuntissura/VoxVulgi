//! Phase 2 voice-pack install (`install_phase2_packs_v1`), following the SQLite runner arm: the
//! same per-job journal (`logs/install/phase2/<job>/state.json`), the shared `latest.json` that
//! Diagnostics reads, per-step logs with captured pip output, live transfer observation, resume of
//! steps a previous run finished, and the same progress and failure text. Installation work runs
//! through the unchanged `tools::install_*` functions.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::execute::DesktopJobTypePublication;
use super::{InstallPhase2Params, INSTALL_PHASE2_JOB_KIND};
use crate::jobs::{self, JobRow};
use crate::paths::AppPaths;
use crate::surreal_desktop_asr::check_canceled;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, TrialWork};
use crate::{tools, EngineError, Result};

// Same serialized shape as the SQLite `Phase2InstallStep` / `Phase2InstallState` journal.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Phase2InstallStep {
    id: String,
    title: String,
    status: String,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    estimated_bytes: Option<u64>,
    delta_bytes: Option<i64>,
    error: Option<String>,
    log_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Phase2InstallState {
    schema_version: u32,
    job_id: String,
    started_at_ms: i64,
    updated_at_ms: i64,
    steps: Vec<Phase2InstallStep>,
}

fn write_state(path: &Path, latest: &Path, state: &Phase2InstallState) -> Result<()> {
    let json = serde_json::to_string_pretty(state)?;
    std::fs::write(path, format!("{json}\n"))?;
    // Best-effort copy to a stable "latest" location.
    let _ = std::fs::write(latest, format!("{json}\n"));
    Ok(())
}

fn append_log_line(path: &Path, line: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{}", line.trim_end());
    }
}

fn install_step(paths: &AppPaths, step_id: &str, force: bool, log_path: &Path) -> Result<()> {
    let log = |line: &str| append_log_line(log_path, line);
    match step_id {
        "portable_python_win64" => {
            if tools::python_toolchain_status(paths).base_available {
                log("skip: base python already available");
            } else {
                log("install: portable python");
                tools::install_portable_python(paths)?;
            }
        }
        "python_toolchain" => {
            log("install: python toolchain");
            tools::install_python_toolchain(paths)?;
        }
        "spleeter" => {
            log("install: spleeter pack");
            if force { tools::install_spleeter_pack(paths)?; } else { tools::install_spleeter_pack_if_needed(paths)?; }
        }
        "diarization" => {
            log("install: diarization pack");
            if force { tools::install_diarization_pack(paths)?; } else { tools::install_diarization_pack_if_needed(paths)?; }
        }
        "tts_preview" => {
            log("install: tts preview pack");
            if force { tools::install_tts_preview_pack(paths)?; } else { tools::install_tts_preview_pack_if_needed(paths)?; }
        }
        "tts_neural_local_v1" => {
            log("install: neural tts local v1 pack");
            if force {
                tools::install_tts_neural_local_v1_pack(paths)?;
            } else {
                tools::install_tts_neural_local_v1_pack_if_needed(paths)?;
            }
        }
        "tts_voice_preserving_local_v1" => {
            log("install: voice-preserving dub pack");
            if force {
                tools::install_tts_voice_preserving_local_v1_pack(paths)?;
            } else {
                tools::install_tts_voice_preserving_local_v1_pack_if_needed(paths)?;
            }
        }
        "voice_clone_cosyvoice_v1" => {
            log("install: CosyVoice 2 voice-clone pack");
            if force {
                tools::install_voice_clone_cosyvoice_v1_pack(paths)?;
            } else {
                tools::install_voice_clone_cosyvoice_v1_pack_if_needed(paths)?;
            }
        }
        other => return Err(EngineError::InstallFailed(format!("unknown phase2 pack step id: {other}"))),
    }
    Ok(())
}

impl SurrealTrial {
    pub(super) fn run_install_phase2(
        &self, work: &TrialWork, paths: &AppPaths, canceled: &dyn Fn() -> bool,
    ) -> Result<DesktopJobTypePublication> {
        let job_id = work.id.as_str();
        let params: InstallPhase2Params = serde_json::from_value(work.params.clone()).unwrap_or_default();
        check_canceled(&canceled)?;
        jobs::log_line(paths, job_id, "info", "install_phase2_packs_begin", json!({}))?;
        let phase2_root = paths.install_logs_dir().join("phase2");
        let install_root = phase2_root.join(job_id);
        std::fs::create_dir_all(&install_root)?;
        let state_path = install_root.join("state.json");
        let latest_path = phase2_root.join("latest.json");
        let started_at_ms = now_ms();

        // Resume steps a previous run finished while the current pack state still satisfies them.
        let prior_done: std::collections::HashMap<String, Phase2InstallStep> = std::fs::read_to_string(&latest_path).ok()
            .and_then(|raw| serde_json::from_str::<Phase2InstallState>(&raw).ok())
            .map(|prior| prior.steps.into_iter().filter(|step| step.status == "done")
                .map(|step| (step.id.clone(), step)).collect())
            .unwrap_or_default();
        let mut steps = Vec::new();
        for item in tools::phase2_packs_install_plan() {
            let log_path = install_root.join(format!("{}.log", item.id)).to_string_lossy().to_string();
            let carried = prior_done.get(&item.id).filter(|_| {
                if !item.supported || params.force { return false; }
                let started = std::time::Instant::now();
                let satisfied = tools::phase2_pack_step_satisfied(paths, &item.id);
                let _ = jobs::log_line(paths, job_id, "info", "phase2_existing_pack_status_checked", json!({
                    "step_id": &item.id,
                    "elapsed_ms": started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                    "satisfied": satisfied, "used_for_prior_done_carry": satisfied,
                    "original_status_function_invoked": true,
                }));
                satisfied
            });
            let (status, started, finished, delta) = if !item.supported {
                ("skipped", None, None, None)
            } else if let Some(prior) = carried {
                ("done", prior.started_at_ms, prior.finished_at_ms, prior.delta_bytes)
            } else {
                ("queued", None, None, None)
            };
            steps.push(Phase2InstallStep {
                id: item.id, title: item.title, status: status.to_string(), started_at_ms: started,
                finished_at_ms: finished, estimated_bytes: item.estimated_bytes, delta_bytes: delta,
                error: None, log_path,
            });
        }
        let mut state = Phase2InstallState {
            schema_version: 1, job_id: job_id.to_string(), started_at_ms, updated_at_ms: now_ms(), steps,
        };
        write_state(&state_path, &latest_path, &state)?;
        let total_steps = state.steps.iter().filter(|step| step.status != "skipped").count().max(1);
        let mut completed_steps = state.steps.iter().filter(|step| step.status == "done").count();
        let attempt = u32::try_from(work.attempt).map_err(|_| EngineError::InstallFailed("Invalid install attempt".into()))?;

        for index in 0..state.steps.len() {
            check_canceled(&canceled)?;
            if matches!(state.steps[index].status.as_str(), "skipped" | "done") {
                continue;
            }
            let (step_id, step_title, log_path) = {
                let step = &mut state.steps[index];
                step.status = "running".to_string();
                step.started_at_ms = Some(now_ms());
                step.error = None;
                state.updated_at_ms = now_ms();
                (step.id.clone(), step.title.clone(), PathBuf::from(&step.log_path))
            };
            write_state(&state_path, &latest_path, &state)?;
            append_log_line(&log_path, &format!("begin step={step_id} title={step_title}"));
            let before = crate::diagnostics::directory_size_bytes_best_effort(&paths.python_toolchain_dir()) as i64;
            let transfer = crate::phase2_transfer_live::enter_step_with_archive(paths, job_id, attempt, &step_id,
                Some(jobs::phase2_hf_archive_sink(paths.clone(), None, log_path.clone())));
            let result = jobs::run_phase2_logged_install(
                jobs::phase2_pip_output_sink(paths.clone(), None, log_path.clone()),
                || install_step(paths, &step_id, params.force, &log_path),
            );
            drop(transfer);
            let after = crate::diagnostics::directory_size_bytes_best_effort(&paths.python_toolchain_dir()) as i64;
            let delta_bytes = after.saturating_sub(before);
            let finished_at_ms = now_ms();
            match result {
                Ok(()) => {
                    let step = &mut state.steps[index];
                    step.status = "done".to_string();
                    step.delta_bytes = Some(delta_bytes);
                    step.finished_at_ms = Some(finished_at_ms);
                    append_log_line(&log_path, "done");
                    completed_steps += 1;
                }
                Err(error) => {
                    let step = &mut state.steps[index];
                    step.status = "failed".to_string();
                    step.delta_bytes = Some(delta_bytes);
                    step.finished_at_ms = Some(finished_at_ms);
                    step.error = Some(error.to_string());
                    state.updated_at_ms = now_ms();
                    write_state(&state_path, &latest_path, &state)?;
                    append_log_line(&log_path, &format!("failed: {error}"));
                    return Err(error);
                }
            }
            state.updated_at_ms = now_ms();
            write_state(&state_path, &latest_path, &state)?;
            self.desktop_localization_job_progress(work, 0.10 + 0.85 * (completed_steps as f32 / total_steps as f32))?;
        }

        self.desktop_localization_job_progress(work, 0.98)?;
        jobs::log_line(paths, job_id, "info", "install_phase2_packs_done", json!({
            "state_path": &state_path, "latest_path": &latest_path, "install_root": &install_root,
        }))?;
        if let Some(request) = params.resume_localization_run {
            check_canceled(&canceled)?;
            jobs::log_line(paths, job_id, "info", "install_phase2_resume_localization_begin", json!({
                "item_id": &request.item_id, "output_mode": &request.output_mode,
            }))?;
            let summary = self.desktop_start_localization_run(paths, request).map_err(EngineError::InstallFailed)?;
            jobs::log_line(paths, job_id, "info", "install_phase2_resume_localization_queued", json!({
                "batch_id": summary.batch_id, "item_id": summary.item_id, "stage": summary.stage,
                "queued_jobs": summary.queued_jobs.iter().map(|job| json!({"id": job.id, "job_type": job.job_type}))
                    .collect::<Vec<_>>(),
            }))?;
        }
        Ok(DesktopJobTypePublication::plain())
    }

    /// SQLite `phase2_transfer_status_readback`, reading the canonical install job from the store:
    /// the exact job, its running journal step and the live pip / Hugging Face transfer.
    pub fn desktop_phase2_transfer_status(&self, paths: &AppPaths, job_id: &str) -> std::result::Result<Value, String> {
        uuid::Uuid::parse_str(job_id).map_err(|_| "invalid exact install job ID".to_string())?;
        let empty = json!({"canonical_install": null, "owner": null, "transfer": null});
        let Some(job) = self.desktop_phase2_install_job(job_id)? else { return Ok(empty) };
        let receipt = json!({"id": job.id, "job_type": job.job_type, "attempt_no": job.attempt_no,
            "status": job.status, "progress": job.progress, "error": job.error});
        if job.status != jobs::JobStatus::Running {
            return Ok(json!({"canonical_install": receipt, "owner": null, "transfer": null}));
        }
        let path = paths.install_logs_dir().join("phase2").join(job_id).join("state.json");
        let journal = std::fs::File::open(&path).ok().and_then(|file| {
            use std::io::Read;
            let mut bytes = Vec::new();
            file.take(1_048_577).read_to_end(&mut bytes).ok()?;
            if bytes.len() > 1_048_576 { return None; }
            serde_json::from_slice::<Value>(&bytes).ok()
        });
        let step = journal.as_ref().filter(|state| state["job_id"].as_str() == Some(job_id))
            .and_then(|state| state["steps"].as_array())
            .and_then(|steps| steps.iter().find(|step| step["status"] == "running"))
            .and_then(|step| step["id"].as_str());
        let owner = step.map(|step| json!({"job_id": job_id, "attempt_no": job.attempt_no,
            "job_type": INSTALL_PHASE2_JOB_KIND, "job_status": "running", "step_id": step, "step_status": "running"}));
        let transfer = step.and_then(|step| crate::phase2_transfer_live::snapshot(paths, job_id, job.attempt_no, step));
        Ok(json!({"canonical_install": receipt, "owner": owner, "transfer": transfer}))
    }

    /// The exact Phase 2 install job, read by record id.
    pub fn desktop_phase2_install_job(&self, job_id: &str) -> std::result::Result<Option<JobRow>, String> {
        Ok(self.desktop_jobs_by_exact_ids(std::iter::once(job_id))?.pop()
            .filter(|job| job.job_type == INSTALL_PHASE2_JOB_KIND))
    }

    /// SQLite `phase2_canonical_install`: the exact install job when `job_id` is given, otherwise
    /// the newest running install, else the newest queued one; `held` when queued under a paused queue.
    pub fn desktop_phase2_canonical_install(
        &self, job_id: Option<&str>,
    ) -> std::result::Result<Option<DesktopPhase2CanonicalInstall>, String> {
        let rows = match job_id {
            Some(id) => {
                let mut vars = crate::surreal_desktop_localization::identifier_binding(id);
                vars["kind"] = json!(INSTALL_PHASE2_JOB_KIND);
                let rows = self.query(CANONICAL_EXACT, vars)?;
                vec![rows.get(1).cloned().unwrap_or(Value::Null), rows.get(2).cloned().unwrap_or(Value::Null)]
            }
            None => {
                let rows = self.query(CANONICAL_ACTIVE, json!({"kind": INSTALL_PHASE2_JOB_KIND}))?;
                let pick = [1, 2].iter().find_map(|index| rows.get(*index)
                    .and_then(Value::as_array).and_then(|rows| rows.first()).cloned());
                vec![rows.first().cloned().unwrap_or(Value::Null), json!(pick.into_iter().collect::<Vec<_>>())]
            }
        };
        let paused = rows[0].as_str().is_some_and(|value| value.trim() == "1" || value.trim().eq_ignore_ascii_case("true"));
        let Some(row) = rows[1].as_array().and_then(|rows| rows.first()) else { return Ok(None) };
        let params: Value = serde_json::from_str(row["params_json"].as_str().unwrap_or("{}"))
            .map_err(|error| error.to_string())?;
        let status = row["status"].as_str().unwrap_or_default().to_string();
        Ok(Some(DesktopPhase2CanonicalInstall {
            id: row["vv_id"].as_str().unwrap_or_default().to_string(),
            attempt_no: row["attempt_no"].as_u64().and_then(|value| u32::try_from(value).ok())
                .ok_or("Invalid install attempt")?,
            held: status == "queued" && paused,
            status,
            force: params.get("force").and_then(Value::as_bool).unwrap_or(false),
        }))
    }
}

/// `lib.rs` `Phase2CanonicalInstall` fields, read from the store.
pub struct DesktopPhase2CanonicalInstall {
    pub id: String,
    pub attempt_no: u32,
    pub status: String,
    pub force: bool,
    pub held: bool,
}

const CANONICAL_EXACT: &str = r#"
LET $exact = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE value FROM ONLY meta:jobs_queue_paused;
SELECT vv_id, attempt_no, status, params_json FROM type::record('job', $exact) WHERE type = $kind;
"#;

// Separate indexed statements: running first, then queued, newest first (SQLite ordering).
const CANONICAL_ACTIVE: &str = r#"
SELECT VALUE value FROM ONLY meta:jobs_queue_paused;
SELECT vv_id, attempt_no, status, params_json, created_at_ms FROM job
    WHERE type = $kind AND status = 'running' ORDER BY created_at_ms DESC LIMIT 1;
SELECT vv_id, attempt_no, status, params_json, created_at_ms FROM job
    WHERE type = $kind AND status = 'queued' ORDER BY created_at_ms DESC LIMIT 1;
"#;
