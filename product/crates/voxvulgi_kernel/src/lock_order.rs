//! Lock-order assertion (plan topic capture, VV-0359-TD): the save lock comes before the engine
//! write lock; code holding the engine write lock never takes the save lock.
//!
//! Each thread keeps a stack of held levels. Acquiring a level is allowed only when every held
//! level is lower. A violation panics with debug assertions or under `cfg(test)`; in release it
//! increments a process counter and calls the sink. [`enter_counting`] is the release behaviour
//! without the panic, for tests of that path.

use serde::Serialize;
use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum LockLevel {
    SaveLock = 10,
    EngineWrite = 20,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LockViolation {
    pub held: LockLevel,
    pub requested: LockLevel,
}

thread_local! {
    static HELD: RefCell<Vec<LockLevel>> = const { RefCell::new(Vec::new()) };
}

static VIOLATIONS: AtomicU64 = AtomicU64::new(0);
static SINK: RwLock<Option<fn(LockViolation)>> = RwLock::new(None);

/// Proof that this thread holds `level`; dropping it pops the level. Not `Send`.
#[derive(Debug)]
pub struct LockToken {
    level: LockLevel,
    _not_send: PhantomData<*const ()>,
}

impl LockToken {
    pub fn level(&self) -> LockLevel {
        self.level
    }
}

impl Drop for LockToken {
    fn drop(&mut self) {
        let level = self.level;
        let _ = HELD.try_with(|held| {
            let mut held = held.borrow_mut();
            if let Some(pos) = held.iter().rposition(|l| *l == level) {
                held.remove(pos);
            }
        });
    }
}

fn check(level: LockLevel) -> Option<LockViolation> {
    HELD.with(|held| {
        held.borrow()
            .iter()
            .copied()
            .filter(|h| *h >= level)
            .max()
            .map(|held| LockViolation { held, requested: level })
    })
}

fn push(level: LockLevel) -> LockToken {
    HELD.with(|held| held.borrow_mut().push(level));
    LockToken { level, _not_send: PhantomData }
}

fn record(violation: LockViolation) {
    VIOLATIONS.fetch_add(1, Ordering::SeqCst);
    let sink = SINK.read().map(|s| *s).unwrap_or(None);
    if let Some(sink) = sink {
        sink(violation);
    }
}

/// Enter `level` on this thread. A violation panics with debug assertions or under `cfg(test)`,
/// else it is counted and reported to the sink.
pub fn enter(level: LockLevel) -> LockToken {
    if let Some(violation) = check(level) {
        if cfg!(any(debug_assertions, test)) {
            panic!("lock order violated: {:?} then {:?}", violation.held, violation.requested);
        }
        record(violation);
    }
    push(level)
}

/// The release-mode path of [`enter`]: never panics; counts and reports a violation.
pub fn enter_counting(level: LockLevel) -> LockToken {
    if let Some(violation) = check(level) {
        record(violation);
    }
    push(level)
}

/// Violations counted since process start (release path only).
pub fn violations() -> u64 {
    VIOLATIONS.load(Ordering::SeqCst)
}

/// Install the function called on every counted violation (the host writes a trace row).
pub fn set_violation_sink(sink: fn(LockViolation)) {
    if let Ok(mut slot) = SINK.write() {
        *slot = Some(sink);
    }
}

/// Levels this thread holds, oldest first.
pub fn held() -> Vec<LockLevel> {
    HELD.with(|held| held.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    #[should_panic(expected = "lock order violated: EngineWrite then SaveLock")]
    fn wp0359_lock_order_engine_then_save_panics() {
        let _engine = enter(LockLevel::EngineWrite);
        let _save = enter(LockLevel::SaveLock);
    }

    #[test]
    #[should_panic(expected = "lock order violated: SaveLock then SaveLock")]
    fn wp0359_lock_order_save_twice_panics() {
        let _first = enter(LockLevel::SaveLock);
        let _second = enter(LockLevel::SaveLock);
    }

    #[test]
    fn wp0359_lock_order_save_then_engine_ok() {
        {
            let _save = enter(LockLevel::SaveLock);
            let engine = enter(LockLevel::EngineWrite);
            assert_eq!(held(), vec![LockLevel::SaveLock, LockLevel::EngineWrite]);
            drop(engine);
            assert_eq!(held(), vec![LockLevel::SaveLock]);
            // engine again after release is fine
            let _engine = enter(LockLevel::EngineWrite);
        }
        assert!(held().is_empty());
        let _save = enter(LockLevel::SaveLock);
    }

    static SINK_CALLS: AtomicU64 = AtomicU64::new(0);
    fn sink(violation: LockViolation) {
        assert_eq!(violation, LockViolation { held: LockLevel::EngineWrite, requested: LockLevel::SaveLock });
        SINK_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn wp0359_lock_order_release_counts_without_panic() {
        set_violation_sink(sink);
        let before = violations();
        let engine = enter_counting(LockLevel::EngineWrite);
        let save = enter_counting(LockLevel::SaveLock);
        assert_eq!(violations(), before + 1);
        assert_eq!(SINK_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(save.level(), LockLevel::SaveLock);
        drop(engine);
        drop(save);
        assert!(held().is_empty());
        let _ok = enter_counting(LockLevel::SaveLock);
        assert_eq!(violations(), before + 1, "a legal order counts nothing");
    }
}
