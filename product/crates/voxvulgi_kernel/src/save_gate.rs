//! The process-wide save gate (decision save-sequence, plan Appendix E "Saving").
//!
//! One save at a time holds the gate; at most [`SaveGate::MAX_WAITING`] wait, the next answers
//! BUSY at once. A waiting save checks its cancel flag every 50 ms. Entering takes the lock-order
//! level `SaveLock`. Only the journal append and the one commit happen while it is held.

use crate::error::{ErrorCode, SbError};
use crate::lock_order::{self, LockLevel, LockToken};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Cancel flag shared between a waiting save and `sourcebook.operation.cancel`.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        CancelFlag(Arc::new(AtomicBool::new(false)))
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Monotonic milliseconds; injected in tests.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
/// Called once when a guard is released after holding the gate longer than [`SaveGate::SLOW_HOLD_MS`].
pub type SlowHoldSink = Arc<dyn Fn(HoldReport) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoldReport {
    pub wait_ms: u64,
    pub held_ms: u64,
}

#[derive(Default)]
struct State {
    held: bool,
    waiting: usize,
}

pub struct SaveGate {
    state: Mutex<State>,
    freed: Condvar,
    clock: Clock,
    slow_sink: Mutex<Option<SlowHoldSink>>,
}

fn real_clock() -> Clock {
    let start = Instant::now();
    Arc::new(move || start.elapsed().as_millis() as u64)
}

impl SaveGate {
    pub const MAX_WAITING: usize = 4;
    /// Holding the gate longer than this writes one `sourcebook_save_slow` row.
    pub const SLOW_HOLD_MS: u64 = 250;
    pub const POLL: Duration = Duration::from_millis(50);
    pub const BUSY_RETRY_AFTER_MS: u64 = 250;

    fn with_clock(clock: Clock) -> SaveGate {
        SaveGate { state: Mutex::new(State::default()), freed: Condvar::new(), clock, slow_sink: Mutex::new(None) }
    }

    /// The one gate of the process.
    pub fn global() -> &'static SaveGate {
        static GATE: OnceLock<SaveGate> = OnceLock::new();
        GATE.get_or_init(|| SaveGate::with_clock(real_clock()))
    }

    /// A separate gate for tests (production uses [`SaveGate::global`]).
    pub fn new_for_test() -> SaveGate {
        SaveGate::with_clock(real_clock())
    }

    /// A separate gate with an injected millisecond clock, for tests.
    pub fn new_for_test_with_clock(clock: Clock) -> SaveGate {
        SaveGate::with_clock(clock)
    }

    /// Install the slow-hold sink (the host writes `sourcebook_save_slow`).
    pub fn set_slow_hold_sink(&self, sink: SlowHoldSink) {
        if let Ok(mut slot) = self.slow_sink.lock() {
            *slot = Some(sink);
        }
    }

    /// Saves waiting for the gate now.
    pub fn waiting(&self) -> usize {
        self.state.lock().map(|s| s.waiting).unwrap_or(0)
    }

    /// Enter the gate. BUSY at once when `MAX_WAITING` saves already wait (retry_after_ms 250);
    /// CANCELLED when `cancel` is set while waiting (checked every 50 ms); BUSY when `timeout`
    /// passes first.
    pub fn enter(&self, cancel: &CancelFlag, timeout: Duration) -> Result<SaveGuard<'_>, SbError> {
        let token = lock_order::enter(LockLevel::SaveLock);
        let started = (self.clock)();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.held && state.waiting == 0 {
            state.held = true;
            return Ok(self.guard(token, started));
        }
        if state.waiting >= Self::MAX_WAITING {
            return Err(SbError::new(ErrorCode::Busy, "Sourcebook is saving other changes; try again in a moment.")
                .with_retry_after(Self::BUSY_RETRY_AFTER_MS));
        }
        state.waiting += 1;
        let deadline = started.saturating_add(timeout.as_millis() as u64);
        loop {
            if !state.held {
                state.waiting -= 1;
                state.held = true;
                return Ok(self.guard(token, started));
            }
            if cancel.is_cancelled() {
                state.waiting -= 1;
                return Err(SbError::new(ErrorCode::Cancelled, "The save was cancelled before it started; nothing was saved."));
            }
            if (self.clock)() >= deadline {
                state.waiting -= 1;
                return Err(SbError::new(ErrorCode::Busy, "Sourcebook is still saving other changes; try again in a moment.")
                    .with_retry_after(Self::BUSY_RETRY_AFTER_MS));
            }
            state = self.freed.wait_timeout(state, Self::POLL).map(|(s, _)| s).unwrap_or_else(|p| p.into_inner().0);
        }
    }

    fn guard(&self, token: LockToken, started: u64) -> SaveGuard<'_> {
        let entered = (self.clock)();
        SaveGuard { gate: self, _token: token, wait_ms: entered.saturating_sub(started), entered }
    }

    fn release(&self, report: HoldReport) {
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.held = false;
        }
        self.freed.notify_all();
        if report.held_ms > Self::SLOW_HOLD_MS {
            let sink = self.slow_sink.lock().ok().and_then(|s| s.clone());
            if let Some(sink) = sink {
                sink(report);
            }
        }
    }
}

/// Holding the gate. Dropping it releases the gate (and reports a slow hold once).
pub struct SaveGuard<'a> {
    gate: &'a SaveGate,
    _token: LockToken,
    wait_ms: u64,
    entered: u64,
}

impl SaveGuard<'_> {
    pub fn wait_ms(&self) -> u64 {
        self.wait_ms
    }
    pub fn held_ms(&self) -> u64 {
        (self.gate.clock)().saturating_sub(self.entered)
    }
}

impl Drop for SaveGuard<'_> {
    fn drop(&mut self) {
        let report = HoldReport { wait_ms: self.wait_ms, held_ms: self.held_ms() };
        self.gate.release(report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use std::sync::mpsc;
    use std::thread;

    fn manual_clock() -> (Arc<AtomicU64>, Clock) {
        let now = Arc::new(AtomicU64::new(1_000));
        let read = Arc::clone(&now);
        (now, Arc::new(move || read.load(Ordering::SeqCst)))
    }

    fn wait_for(gate: &SaveGate, waiting: usize) {
        let start = Instant::now();
        while gate.waiting() != waiting {
            assert!(start.elapsed() < Duration::from_secs(5), "waiting never reached {waiting}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn wp0359_save_gate_fifth_waiter_busy() {
        let gate = SaveGate::new_for_test();
        let flags: Vec<CancelFlag> = (0..4).map(|_| CancelFlag::new()).collect();
        thread::scope(|scope| {
            let holder = gate.enter(&CancelFlag::new(), Duration::from_secs(5)).unwrap();
            let (tx, rx) = mpsc::channel();
            for flag in &flags {
                let tx = tx.clone();
                let gate = &gate;
                scope.spawn(move || {
                    let result = gate.enter(flag, Duration::from_secs(10)).map(|g| g.wait_ms());
                    tx.send(result.map_err(|e| e.code)).unwrap();
                });
            }
            wait_for(&gate, 4);
            let gate_ref = &gate;
            let (fifth, elapsed) = scope
                .spawn(move || {
                    let started = Instant::now();
                    let result = gate_ref.enter(&CancelFlag::new(), Duration::from_secs(10)).err();
                    (result, started.elapsed())
                })
                .join()
                .unwrap();
            let fifth = fifth.expect("fifth must not enter");
            assert!(elapsed < Duration::from_millis(50), "BUSY must answer at once");
            assert_eq!(fifth.code, ErrorCode::Busy);
            assert_eq!(fifth.retry_after_ms, Some(250));
            drop(holder);
            for _ in 0..4 {
                assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_ok());
            }
        });
        assert_eq!(gate.waiting(), 0);
        let _again = gate.enter(&CancelFlag::new(), Duration::from_secs(1)).unwrap();
    }

    #[test]
    fn wp0359_save_gate_cancel_within_one_second() {
        let gate = SaveGate::new_for_test();
        thread::scope(|scope| {
            let _holder = gate.enter(&CancelFlag::new(), Duration::from_secs(5)).unwrap();
            let flag = CancelFlag::new();
            let waiter_flag = flag.clone();
            let gate_ref = &gate;
            let waiter = scope.spawn(move || {
                let result = gate_ref.enter(&waiter_flag, Duration::from_secs(30));
                (result.err().map(|e| e.code), Instant::now())
            });
            wait_for(&gate, 1);
            let cancelled_at = Instant::now();
            flag.cancel();
            let (code, ended) = waiter.join().unwrap();
            assert_eq!(code, Some(ErrorCode::Cancelled));
            assert!(ended.duration_since(cancelled_at) < Duration::from_millis(1_000));
            assert_eq!(gate.waiting(), 0);
        });
    }

    #[test]
    fn wp0359_save_gate_slow_hold_reported() {
        let (now, clock) = manual_clock();
        let gate = SaveGate::new_for_test_with_clock(clock);
        let reports = Arc::new(Mutex::new(Vec::new()));
        let sink_reports = Arc::clone(&reports);
        gate.set_slow_hold_sink(Arc::new(move |r| sink_reports.lock().unwrap().push(r)));

        let fast = gate.enter(&CancelFlag::new(), Duration::from_secs(1)).unwrap();
        now.fetch_add(250, Ordering::SeqCst);
        assert_eq!(fast.held_ms(), 250);
        drop(fast);
        assert!(reports.lock().unwrap().is_empty(), "250 ms is not slow");

        let slow = gate.enter(&CancelFlag::new(), Duration::from_secs(1)).unwrap();
        now.fetch_add(251, Ordering::SeqCst);
        drop(slow);
        assert_eq!(*reports.lock().unwrap(), vec![HoldReport { wait_ms: 0, held_ms: 251 }]);
    }

    #[test]
    fn wp0359_save_gate_timeout_is_busy_with_injected_clock() {
        let (now, clock) = manual_clock();
        let gate = SaveGate::new_for_test_with_clock(clock);
        thread::scope(|scope| {
            let _holder = gate.enter(&CancelFlag::new(), Duration::from_secs(1)).unwrap();
            let gate_ref = &gate;
            let waiter = scope.spawn(move || gate_ref.enter(&CancelFlag::new(), Duration::from_millis(500)).err().map(|e| (e.code, e.retry_after_ms)));
            wait_for(&gate, 1);
            now.fetch_add(500, Ordering::SeqCst);
            assert_eq!(waiter.join().unwrap(), Some((ErrorCode::Busy, Some(250))));
        });
    }

    #[test]
    #[should_panic(expected = "lock order violated: EngineWrite then SaveLock")]
    fn wp0359_save_gate_under_engine_lock_panics() {
        let gate = SaveGate::new_for_test();
        let _engine = lock_order::enter(LockLevel::EngineWrite);
        let _guard = gate.enter(&CancelFlag::new(), Duration::from_secs(1));
    }
}
