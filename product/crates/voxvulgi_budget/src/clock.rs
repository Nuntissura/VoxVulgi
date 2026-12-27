//! The toolbox's clock: the wall clock, or a time fixed for the calling thread by a test, so
//! nothing about the day budget depends on when a test runs. (Moved here from `voxvulgi_toolbox`,
//! which still names it as `voxvulgi_toolbox::clock`.)

use std::cell::Cell;

thread_local! {
    static FIXED: Cell<Option<i64>> = const { Cell::new(None) };
}

/// Now in epoch milliseconds: the time fixed for this thread, else the wall clock.
pub fn now_ms() -> i64 {
    FIXED.with(Cell::get).unwrap_or_else(voxvulgi_kernel::now_ms)
}

struct Restore(Option<i64>);

impl Drop for Restore {
    fn drop(&mut self) {
        FIXED.with(|fixed| fixed.set(self.0));
    }
}

/// Runs `work` with this thread's toolbox clock fixed at `now_ms` (the commands a registry
/// dispatches run on the calling thread).
pub fn with_now<T>(now_ms: i64, work: impl FnOnce() -> T) -> T {
    let _restore = Restore(FIXED.with(|fixed| fixed.replace(Some(now_ms))));
    work()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0373_clock_fixed_per_thread_and_restored() {
        assert!(now_ms() > 1_700_000_000_000);
        let inner = with_now(5, || (now_ms(), with_now(7, now_ms), now_ms(), std::thread::spawn(now_ms).join().unwrap()));
        assert_eq!((inner.0, inner.1, inner.2), (5, 7, 5));
        assert!(inner.3 > 1_700_000_000_000, "another thread keeps the wall clock");
        assert!(now_ms() > 1_700_000_000_000);
    }
}
