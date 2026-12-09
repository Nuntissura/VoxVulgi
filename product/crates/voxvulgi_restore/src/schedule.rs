//! The daily upkeep schedule (WP-0363 MT-01 S2, decision split-first), moved as it was from the
//! host's `upkeep.rs`; the host's upkeep thread imports it.

pub const FIRST_DELAY_MS: i64 = 10 * 60 * 1000;
pub const EVERY_MS: i64 = 24 * 60 * 60 * 1000;
/// A slot that could not run (saves off, a restore running) is tried again after this.
pub const RETRY_MS: i64 = 60 * 1000;

/// When the next daily slot is due (an injected clock in tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    pub next_ms: i64,
}

impl Schedule {
    pub fn new(started_ms: i64) -> Schedule {
        Schedule { next_ms: started_ms + FIRST_DELAY_MS }
    }

    /// Whether a slot runs at `now`; moves the next slot on.
    pub fn due(&mut self, now: i64, saves_on: bool, restore_running: bool) -> bool {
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
