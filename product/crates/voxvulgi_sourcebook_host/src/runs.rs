//! Starts the background runs of the run table, which moved to `voxvulgi_sourcebook::runs` (WP-0361
//! split, VV-0361-TD-001); the host keeps `start` because it spawns the run's thread with the `Host`.

use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::{json, Value};
use voxvulgi_kernel::{ErrorCode, SbError};

pub(crate) use voxvulgi_sourcebook::runs::*;

use crate::Host;

/// Starts `work` as a background run; answers `{run_id}` at once (also for a reused operation id).
pub(crate) fn start(
    host: &Host, run_id: String, kind: &'static str, input_hash: String,
    work: impl FnOnce(&Host, &RunCtx) -> Result<Finished, (SbError, Value)> + Send + 'static,
) -> Result<Value, SbError> {
    let arc = host.arc().ok_or_else(|| SbError::new(ErrorCode::NotReady, "VoxVulgi is still starting; try again in a moment."))?;
    let Some(cancel) = host.runs.admit(&run_id, kind, &input_hash)? else {
        return Ok(json!({"run_id": run_id}));
    };
    host.in_flight.fetch_add(1, Ordering::SeqCst);
    let id = run_id.clone();
    let spawned = std::thread::Builder::new().name("vv-sourcebook-run".into()).spawn(move || {
        let started = Instant::now();
        let ctx = RunCtx { run_id: id.clone(), cancel, table: &arc.runs };
        let result = work(&arc, &ctx);
        let (state, counts) = arc.runs.finish(&id, result);
        let phase = arc.runs.status(Some(&id)).ok().and_then(|v| v["phase"].as_str().map(str::to_owned));
        arc.emit("sourcebook_run", json!({
            "run_id": id, "kind": kind, "state": state, "phase": phase, "counts": counts, "elapsed_ms": started.elapsed().as_millis() as u64,
        }), if state == "failed" { "warn" } else { "info" });
        arc.in_flight.fetch_sub(1, Ordering::SeqCst);
    });
    if let Err(error) = spawned {
        host.in_flight.fetch_sub(1, Ordering::SeqCst);
        host.runs.finish(&run_id, Err((SbError::new(ErrorCode::StoreUnavailable, format!("The run could not start ({error}).")), Value::Null)));
        return Err(SbError::new(ErrorCode::StoreUnavailable, format!("The run could not start ({error}).")));
    }
    Ok(json!({"run_id": run_id}))
}
