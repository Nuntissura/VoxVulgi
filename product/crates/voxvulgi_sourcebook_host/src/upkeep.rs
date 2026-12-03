//! Daily upkeep (lead decisions removal-check and picture-hashing, VV-0364-TD-019, TD-020): the
//! removal check then picture hashing, first 10 minutes after start and then every 24 hours while
//! VoxVulgi is open; never in Safe Mode (the thread is started only where the queue runs), never
//! while saves are off or a restore runs (TD-038). The shutdown window of the removal check runs
//! before the closing checkpoint, at most 500 ms, skipped when the save gate is busy.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use voxvulgi_kernel::{now_ms, CancelFlag};
use voxvulgi_restore::HashLimits;

use crate::gallery::{picture_count, picture_hash_count};
use crate::restore_host::{hash_pictures, removed_daily, removed_shutdown};
use crate::Host;

pub(crate) const FIRST_DELAY_MS: i64 = 10 * 60 * 1000;
pub(crate) const EVERY_MS: i64 = 24 * 60 * 60 * 1000;
/// A slot that could not run (saves off, a restore running) is tried again after this.
pub(crate) const RETRY_MS: i64 = 60 * 1000;

/// When the next daily slot is due (an injected clock in tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Schedule {
    pub next_ms: i64,
}

impl Schedule {
    pub(crate) fn new(started_ms: i64) -> Schedule {
        Schedule { next_ms: started_ms + FIRST_DELAY_MS }
    }

    /// Whether a slot runs at `now`; moves the next slot on.
    pub(crate) fn due(&mut self, now: i64, saves_on: bool, restore_running: bool) -> bool {
        if now < self.next_ms {
            return false;
        }
        if !saves_on || restore_running {
            self.next_ms = now + RETRY_MS;
            return false;
        }
        self.next_ms = now + EVERY_MS;
        true
    }
}

/// One daily slot: the removal check, then picture hashing (each traced).
fn slot(host: &Host) {
    let cancel = &host.upkeep_cancel;
    if let Err(error) = removed_daily(host, cancel) {
        host.emit("sourcebook_removed_check", json!({"mode": "daily", "error": error.code.as_str()}), "warn");
    }
    if cancel.is_cancelled() || host.runs.restore_running() {
        return;
    }
    if let Err(error) = hash_pictures(host, HashLimits::daily(), &|_| {}, cancel) {
        host.emit("sourcebook_pictures_hash", json!({"error": error.code.as_str()}), "warn");
    }
}

pub(crate) fn start(host: &Arc<Host>) {
    let Ok(mut slot_handle) = host.upkeep_thread.lock() else { return };
    if slot_handle.is_some() {
        return;
    }
    let weak = Arc::downgrade(host);
    let stop = Arc::clone(&host.upkeep_stop);
    let mut schedule = Schedule::new(host.started_ms);
    *slot_handle = std::thread::Builder::new().name("vv-sourcebook-upkeep".into()).spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(500));
            let Some(host) = weak.upgrade() else { return };
            if host.closing.load(Ordering::SeqCst) {
                return;
            }
            if schedule.due(now_ms(), host.saves.get().0, host.runs.restore_running()) {
                slot(&host);
            }
        }
    }).ok();
    host.emit("sourcebook_upkeep", json!({"started": true, "first_run_ms": FIRST_DELAY_MS}), "info");
}

/// The shutdown window; `null` when skipped (saves off, foreign copy, gate busy).
pub(crate) fn shutdown_window(host: &Host) -> Value {
    if !host.saves.get().0 || crate::binding::is_foreign(host) {
        return Value::Null;
    }
    // Skipped when the save gate is busy (a probe that does not wait).
    match host.gate.enter(&CancelFlag::new(), Duration::ZERO) {
        Ok(guard) => drop(guard),
        Err(_) => return json!({"skipped": "gate_busy"}),
    }
    match removed_shutdown(host) {
        Ok(report) => json!(report),
        Err(error) => json!({"error": error.code.as_str()}),
    }
}

/// `upkeep` of `sourcebook.journal.status`.
pub(crate) fn status(host: &Host) -> Value {
    let upkeep = voxvulgi_restore::read_upkeep(host.port()).unwrap_or_default();
    let total = picture_count(host.port()).ok();
    let hashed = total.and_then(|t| picture_hash_count(host.port(), t).ok());
    json!({
        "removed_last_run_ms": upkeep.removed_last_run_ms, "hash_last_run_ms": upkeep.hash_last_run_ms,
        "pictures_hashed": hashed, "pictures_total": total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0364_upkeep_schedule_injected_clock() {
        let start = 1_000_000;
        let mut schedule = Schedule::new(start);
        assert!(!schedule.due(start + FIRST_DELAY_MS - 1, true, false), "not before 10 minutes");
        assert!(schedule.due(start + FIRST_DELAY_MS, true, false), "first run 10 minutes after start");
        assert!(!schedule.due(start + FIRST_DELAY_MS + EVERY_MS - 1, true, false));
        let day = start + FIRST_DELAY_MS + EVERY_MS;
        // Never during a restore or while saves are off: tried again a minute later.
        assert!(!schedule.due(day, true, true));
        assert_eq!(schedule.next_ms, day + RETRY_MS);
        assert!(!schedule.due(day + RETRY_MS, false, false));
        assert!(schedule.due(day + 2 * RETRY_MS, true, false), "then every 24 hours");
        assert_eq!(schedule.next_ms, day + 2 * RETRY_MS + EVERY_MS);
    }
}
