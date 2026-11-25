//! Startup work that provider requests wait for (operator rule 2026-11-25).
//!
//! The desktop checks for a yt-dlp update and verifies the installed YouTube helper after every
//! start. Until both have ended, successfully or not, YouTube work is not claimed and retries of
//! local failures are not scheduled; TikTok work and the other retries of a start wait for the
//! yt-dlp check. Nothing is held in a launch that does not start that work
//! (Safe Mode, headless), and never longer than `MAX_STARTUP_HOLD`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::paths::AppPaths;
use crate::surreal_trial_providers::Provider;

/// A check that hangs must not hold the lanes for ever.
const MAX_STARTUP_HOLD: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy)]
struct StartupChecks {
    since: Instant,
    tool_update: bool,
    helper_verification: bool,
}

fn checks() -> &'static Mutex<HashMap<PathBuf, StartupChecks>> {
    static CHECKS: OnceLock<Mutex<HashMap<PathBuf, StartupChecks>>> = OnceLock::new();
    CHECKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn with_checks<T>(act: impl FnOnce(&mut HashMap<PathBuf, StartupChecks>) -> T) -> T {
    act(&mut checks().lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// Called before the queue workers start, when this launch will run the startup checks.
pub fn expect_startup_checks(paths: &AppPaths) {
    with_checks(|checks| checks.insert(paths.base_dir.clone(), StartupChecks {
        since: Instant::now(), tool_update: true, helper_verification: true,
    }));
}

/// Ends the yt-dlp update check of this start when dropped, whatever its outcome.
pub struct ToolUpdateCheck(PathBuf);

/// Ends the helper verification of this start when dropped, whatever its outcome.
pub struct HelperVerification(PathBuf);

impl ToolUpdateCheck {
    pub fn begin(paths: &AppPaths) -> Self {
        Self(paths.base_dir.clone())
    }
}

impl HelperVerification {
    pub fn begin(paths: &AppPaths) -> Self {
        Self(paths.base_dir.clone())
    }
}

impl Drop for ToolUpdateCheck {
    fn drop(&mut self) {
        with_checks(|checks| {
            checks.entry(self.0.clone()).and_modify(|checks| checks.tool_update = false);
        });
    }
}

impl Drop for HelperVerification {
    fn drop(&mut self) {
        with_checks(|checks| {
            checks.entry(self.0.clone()).and_modify(|checks| checks.helper_verification = false);
        });
    }
}

fn pending(paths: &AppPaths, waits: impl Fn(&StartupChecks) -> bool) -> bool {
    with_checks(|checks| checks.get(&paths.base_dir)
        .is_some_and(|checks| checks.since.elapsed() < MAX_STARTUP_HOLD && waits(checks)))
}

/// True while work of a provider waits for the startup checks of the tools it uses: YouTube for
/// the yt-dlp check and the helper verification, TikTok for the yt-dlp check.
pub(crate) fn provider_startup_pending(paths: &AppPaths, provider: Provider) -> bool {
    match provider {
        Provider::Youtube => startup_checks_pending(paths),
        Provider::Tiktok => tool_check_pending(paths),
        Provider::Instagram => false,
    }
}

/// True while retries after a start wait for the yt-dlp check of this start.
pub(crate) fn tool_check_pending(paths: &AppPaths) -> bool {
    pending(paths, |checks| checks.tool_update)
}

/// True while retries of local failures wait for the startup checks of this start.
pub(crate) fn startup_checks_pending(paths: &AppPaths) -> bool {
    pending(paths, |checks| checks.helper_verification || checks.tool_update)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k13_m1_every_provider_waits_for_the_checks_of_the_tools_it_uses() {
        let held = |paths: &AppPaths| Provider::ALL.map(|provider| provider_startup_pending(paths, provider));
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(temp.path().join("profile"));
        let other = AppPaths::new(temp.path().join("other"));
        assert_eq!(held(&paths), [false; 3]);
        // A launch that runs no startup checks ends none.
        drop(ToolUpdateCheck::begin(&paths));
        assert!(!startup_checks_pending(&paths));

        expect_startup_checks(&paths);
        assert_eq!((held(&paths), startup_checks_pending(&paths), tool_check_pending(&paths)), ([true, false, true], true, true));
        assert_eq!(held(&other), [false; 3]);
        let verification = HelperVerification::begin(&paths);
        drop(verification);
        assert_eq!((held(&paths), startup_checks_pending(&paths)), ([true, false, true], true), "YouTube waits for the yt-dlp check too");
        // A panicking update check ends it too.
        let update_paths = paths.clone();
        let _ = std::thread::spawn(move || {
            let _check = ToolUpdateCheck::begin(&update_paths);
            panic!("update check failed");
        }).join();
        assert_eq!((held(&paths), startup_checks_pending(&paths)), ([false; 3], false));
        // The other way round.
        expect_startup_checks(&paths);
        drop(ToolUpdateCheck::begin(&paths));
        assert_eq!((held(&paths), startup_checks_pending(&paths)), ([true, false, false], true), "and for the helper verification");
        drop(HelperVerification::begin(&paths));
        assert_eq!(held(&paths), [false; 3]);
    }
}
