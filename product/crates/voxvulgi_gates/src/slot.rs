//! The one Sourcebook job slot (decision host-gate, VV-0367-TD-027): one process-wide slot; `take` waits for it,
//! polling cancel every 250 ms; the guard releases it on drop (job end, error and panic alike).

use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

pub const POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub struct JobSlot {
    holder: Mutex<Option<String>>,
    freed: Condvar,
}

/// Holds the slot until dropped.
#[derive(Debug)]
pub struct SlotGuard {
    slot: Arc<JobSlot>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        *self.slot.holder.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.slot.freed.notify_all();
    }
}

impl JobSlot {
    /// The process-wide slot every Fetcher shares.
    pub fn process() -> Arc<JobSlot> {
        static SLOT: OnceLock<Arc<JobSlot>> = OnceLock::new();
        SLOT.get_or_init(|| Arc::new(JobSlot::default())).clone()
    }

    /// Waits for the slot; None when `cancel` answered true first.
    pub fn take(self: &Arc<Self>, job_id: &str, cancel: &dyn Fn() -> bool) -> Option<SlotGuard> {
        let mut holder = self.holder.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if cancel() {
                return None;
            }
            if holder.is_none() {
                *holder = Some(job_id.to_string());
                return Some(SlotGuard { slot: self.clone() });
            }
            holder = self.freed.wait_timeout(holder, POLL).unwrap_or_else(|p| p.into_inner()).0;
        }
    }

    /// The job holding the slot.
    pub fn holder(&self) -> Option<String> {
        self.holder.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}
