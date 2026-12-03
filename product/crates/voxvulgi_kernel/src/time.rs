//! Time and exact-integer bound. Vault time shapes and date bounds arrive with WP-0362.

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch.
pub type EpochMs = i64;

/// Largest integer a journal line may carry (RFC 8785 binary64 exact range, 2^53 - 1).
pub const MAX_EXACT_INTEGER: u64 = 9_007_199_254_740_991;

/// Wall-clock now in epoch milliseconds (0 if the clock is before 1970).
pub fn now_ms() -> EpochMs {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as EpochMs)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_now_ms_is_recent_and_exact() {
        let now = now_ms();
        assert!(now > 1_700_000_000_000);
        assert!((now as u64) < MAX_EXACT_INTEGER);
    }
}
