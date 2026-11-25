//! When a failed refresh or download is tried again (operator rule 2026-11-25: everything is tried
//! again, at the latest after a restart; only what the operator removed, canceled or stopped is
//! not). Pure rules: nothing here reads a store or the network.

use crate::surreal_trial_providers::Provider;
use crate::youtube_protection::{classify_youtube_outcome, DownloaderOutcomeClass};

pub(crate) const MINUTE_MS: i64 = 60_000;
pub(crate) const HOUR_MS: i64 = 60 * MINUTE_MS;
pub(crate) const DAY_MS: i64 = 24 * HOUR_MS;
const WEEK_MS: i64 = 7 * DAY_MS;

/// Why an attempt failed, as far as the next attempt is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetryKind {
    /// Network, unknown, extractor, incomplete source index: due again soon after a restart.
    Soon,
    /// Storage, a local tool or the YouTube helper: due after the startup checks of a restart.
    Local,
    /// Unavailable, private or not found.
    Unavailable,
    /// The provider limits or blocks requests.
    Blocked,
    /// The provider asks for a sign-in.
    SignIn,
    /// Instagram asks for a security check.
    Challenge,
}

impl RetryKind {
    const ALL: [Self; 6] = [Self::Soon, Self::Local, Self::Unavailable, Self::Blocked, Self::SignIn, Self::Challenge];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Soon => "soon",
            Self::Local => "local",
            Self::Unavailable => "unavailable",
            Self::Blocked => "blocked",
            Self::SignIn => "sign_in",
            Self::Challenge => "challenge",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// First and longest wait of a refresh, and of the provider-wide wait after a refusal.
    pub(crate) fn wait_bounds_ms(self) -> (i64, i64) {
        match self {
            Self::Soon => (5 * MINUTE_MS, 6 * HOUR_MS),
            Self::Local => (5 * MINUTE_MS, HOUR_MS),
            Self::Unavailable | Self::SignIn => (6 * HOUR_MS, DAY_MS),
            Self::Blocked => (HOUR_MS, DAY_MS),
            Self::Challenge => (DAY_MS, 3 * DAY_MS),
        }
    }

    /// The wait after `failures` consecutive failed refreshes (at least one).
    pub(crate) fn refresh_wait_ms(self, failures: i64) -> i64 {
        let (first, longest) = self.wait_bounds_ms();
        let doublings = failures.saturating_sub(1).clamp(0, 20);
        (first << doublings).min(longest)
    }

    /// `refresh_wait_ms` of the first, second, ... consecutive failure, up to the longest wait.
    pub(crate) fn refresh_waits_ms(self) -> Vec<i64> {
        (1..=12).map(|failures| self.refresh_wait_ms(failures)).collect()
    }

    /// The waits of a failed download by the number of automatic retries already made; the last
    /// one repeats. A refusal is not counted: it waits for the end of the provider wait.
    pub(crate) fn download_waits_ms(self) -> &'static [i64] {
        match self {
            Self::Soon | Self::Local => &[HOUR_MS, 6 * HOUR_MS, DAY_MS, 3 * DAY_MS, WEEK_MS],
            Self::Unavailable => &[DAY_MS, 3 * DAY_MS, WEEK_MS],
            Self::SignIn => &[6 * HOUR_MS, DAY_MS, 3 * DAY_MS, WEEK_MS],
            Self::Blocked => &[HOUR_MS],
            Self::Challenge => &[DAY_MS],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProviderFailure {
    /// The failure class stored as `last_failure_class`.
    pub class: &'static str,
    pub kind: RetryKind,
    /// What the operator could do or should know. Display only: it never stops a retry.
    pub attention: Option<&'static str>,
    /// The provider itself refused, so the wait belongs to the whole provider (Instagram, TikTok)
    /// or to the YouTube credential.
    pub refused: bool,
}

impl ProviderFailure {
    const fn new(class: &'static str, kind: RetryKind, attention: Option<&'static str>) -> Self {
        Self { class, kind, attention, refused: false }
    }

    const fn refusal(class: &'static str, kind: RetryKind, attention: &'static str) -> Self {
        Self { class, kind, attention: Some(attention), refused: true }
    }
}

/// The failure of any worker attempt. `provider` is `None` for a direct link or an image source.
pub(crate) fn classify_failure(provider: Option<Provider>, error: &str) -> ProviderFailure {
    match provider {
        Some(Provider::Youtube) => classify_youtube_failure(error),
        Some(provider) => classify_provider_failure(provider.name(), error),
        None => classify_provider_failure("", error),
    }
}

fn classify_youtube_failure(error: &str) -> ProviderFailure {
    let class = classify_youtube_outcome(Some(error));
    match class {
        DownloaderOutcomeClass::RateLimited => ProviderFailure::refusal(
            "adaptive_youtube_cooldown", RetryKind::Blocked, "YouTube refuses requests for now."),
        DownloaderOutcomeClass::PoTokenOrClientCapability => ProviderFailure::new(
            "youtube_po_provider_unavailable", RetryKind::Local, Some("The YouTube download helper is not available.")),
        DownloaderOutcomeClass::AuthenticationRequiredOrInvalid => ProviderFailure::new(
            class.as_str(), RetryKind::SignIn, Some("YouTube asks for a sign-in. Reconnect YouTube in Options.")),
        // One private, removed or members-only video named while listing a source says nothing
        // about the source: that listing is incomplete and is tried again soon.
        DownloaderOutcomeClass::ContentUnavailableOrPrivate if error.contains("index is incomplete") =>
            ProviderFailure::new(class.as_str(), RetryKind::Soon, None),
        DownloaderOutcomeClass::ContentUnavailableOrPrivate => ProviderFailure::new(
            class.as_str(), RetryKind::Unavailable, Some("YouTube says this is unavailable or private.")),
        DownloaderOutcomeClass::StorageOrLocalTool => ProviderFailure::new(
            class.as_str(), RetryKind::Local, Some("A folder could not be written, or a download tool is missing or damaged.")),
        _ if crate::subscriptions::is_confirmed_http_404_refresh_error(Some(error)) => ProviderFailure::new(
            class.as_str(), RetryKind::Unavailable, Some("YouTube could not find this source (404).")),
        _ => ProviderFailure::new(class.as_str(), RetryKind::Soon, None),
    }
}

pub(crate) fn classify_provider_failure(service: &str, error: &str) -> ProviderFailure {
    let text = error.to_ascii_lowercase();
    let contains_any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    const INSTAGRAM_SIGN_IN: &str = "Instagram asks for a sign-in. Reconnect Instagram in Options.";
    const TIKTOK_SIGN_IN: &str = "TikTok asks for a sign-in. Choose a signed-in browser for this subscription.";
    // The provider's own refusal comes first: a source that could not be listed completely often
    // stopped at one.
    if service == "instagram" {
        if contains_any(&["challenge", "checkpoint", "consent_required"]) {
            return ProviderFailure::refusal("challenge_checkpoint", RetryKind::Challenge,
                "Instagram asks for a security check. Open Instagram in your browser and finish the check.");
        }
        if contains_any(&[
            "loginrequiredexception", "login required", "login_required", "session expired", "http 401", "unauthorized",
        ]) {
            return ProviderFailure::refusal("authentication", RetryKind::SignIn, INSTAGRAM_SIGN_IN);
        }
        if names_status_429(&text)
            || contains_any(&["please wait", "rate limit", "too many requests", "temporarily blocked"])
        {
            return ProviderFailure::refusal("rate_limit", RetryKind::Blocked, "Instagram refuses requests for now.");
        }
    } else if service == "tiktok" {
        if contains_any(&["private account", "private profile", "this account is private"]) {
            return ProviderFailure::new("private_content", RetryKind::Unavailable,
                Some("This TikTok profile is private. It needs a signed-in browser that can see it."));
        }
        if contains_any(&[
            "login required", "is requiring login", "log in for access", "log into an account that has access",
            "session expired", "sign in", "http 401", "unauthorized",
        ]) {
            return ProviderFailure::refusal("session", RetryKind::SignIn, TIKTOK_SIGN_IN);
        }
        if contains_any(&["device_id", "app_info", "api_hostname", "api host", "device/app", "invalid api"]) {
            return ProviderFailure::new("device_app_api", RetryKind::Soon,
                Some("TikTok did not accept how VoxVulgi asks for videos. A newer yt-dlp usually fixes this."));
        }
        if names_status_429(&text) || contains_any(&["rate limit", "too many requests", "ip block", "blocked your ip"]) {
            return ProviderFailure::refusal("ip_rate_block", RetryKind::Blocked, "TikTok refuses requests for now.");
        }
    }
    if error.contains("Source incomplete") || error.contains("Publication dates unresolved") {
        return ProviderFailure::new("index_incomplete", RetryKind::Soon,
            Some("Not every post of this source could be listed yet."));
    }
    // A cookie problem found before any request says nothing about the provider.
    if text.contains("cookie") && matches!(service, "instagram" | "tiktok") {
        return if service == "instagram" {
            ProviderFailure::new("authentication", RetryKind::SignIn, Some(INSTAGRAM_SIGN_IN))
        } else {
            ProviderFailure::new("session", RetryKind::SignIn, Some(TIKTOK_SIGN_IN))
        };
    }
    if contains_any(&["no space", "disk full", "access denied", "access is denied", "permission denied", "failed writing", "storage"]) {
        return ProviderFailure::new("storage", RetryKind::Local,
            Some("The folder could not be written. Check the drive or network folder."));
    }
    if contains_any(&[
        "timed out", "timeout", "dns", "connection reset", "connection refused", "network", "http 500", "http 502",
        "http 503", "http 504",
    ]) {
        return ProviderFailure::new("network", RetryKind::Soon, None);
    }
    if contains_any(&[
        "not found", "unavailable", "not available", "deleted", "does not exist", "unsupported url", "private video",
        "video is private", "post is private", "http error 404", "http 404",
    ]) {
        return ProviderFailure::new("content_unavailable", RetryKind::Unavailable,
            Some("The profile or file could not be found. It may be gone or private."));
    }
    if contains_any(&["external tool missing", "provider is not installed", "python", "yt-dlp executable", "version drift"]) {
        return ProviderFailure::new("local_tool", RetryKind::Local,
            Some("A download tool of VoxVulgi is missing or damaged. See Diagnostics."));
    }
    if contains_any(&["unable to extract", "extractor", "graphql", "invalid structured output", "no structured output"]) {
        return ProviderFailure::new("extractor_regression", RetryKind::Soon,
            Some("The site could not be read. A newer download tool usually fixes this."));
    }
    ProviderFailure::new("unknown", RetryKind::Soon, None)
}

/// `429` as a status of its own, not as part of a media identifier.
fn names_status_429(text: &str) -> bool {
    text.match_indices("429").any(|(at, found)| {
        !text[..at].ends_with(|ch: char| ch.is_ascii_alphanumeric())
            && !text[at + found.len()..].starts_with(|ch: char| ch.is_ascii_alphanumeric())
    })
}

/// The kind of a stored failure class, for rows that failed before the kind was stored.
pub(crate) fn kind_of_stored_class(class: &str) -> RetryKind {
    match class {
        "adaptive_youtube_cooldown" | "rate_limited" | "rate_limit" | "ip_rate_block" => RetryKind::Blocked,
        "challenge_checkpoint" => RetryKind::Challenge,
        "authentication" | "session" | "authentication_required_or_invalid" => RetryKind::SignIn,
        "private_content" | "content_unavailable" | "content_unavailable_or_private" => RetryKind::Unavailable,
        "storage" | "local_tool" | "storage_or_local_tool" | "youtube_po_provider_unavailable"
        | "po_token_or_client_capability" => RetryKind::Local,
        _ => RetryKind::Soon,
    }
}

/// A number below `span` that stays the same for one `seed`, so waits of different sources do not
/// end at the same moment.
pub(crate) fn spread_ms(seed: &str, span: i64) -> i64 {
    use sha2::{Digest, Sha256};
    if span <= 1 {
        return 0;
    }
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    i64::try_from(u64::from_le_bytes(bytes) % span.unsigned_abs()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waits(kind: RetryKind) -> Vec<i64> {
        (1..=9).map(|failures| kind.refresh_wait_ms(failures) / MINUTE_MS).collect()
    }

    #[test]
    fn refresh_waits_double_per_consecutive_failure_between_their_bounds() {
        assert_eq!(waits(RetryKind::Soon), [5, 10, 20, 40, 80, 160, 320, 360, 360]);
        assert_eq!(waits(RetryKind::Local), [5, 10, 20, 40, 60, 60, 60, 60, 60]);
        assert_eq!(waits(RetryKind::Unavailable)[..4], [360, 720, 1440, 1440]);
        assert_eq!(waits(RetryKind::SignIn)[..4], [360, 720, 1440, 1440]);
        assert_eq!(waits(RetryKind::Blocked)[..6], [60, 120, 240, 480, 960, 1440]);
        assert_eq!(waits(RetryKind::Challenge)[..4], [1440, 2880, 4320, 4320]);
        assert_eq!(RetryKind::Soon.refresh_wait_ms(0), 5 * MINUTE_MS);
        assert_eq!(RetryKind::Challenge.refresh_wait_ms(i64::MAX), 3 * DAY_MS);
        for kind in RetryKind::ALL {
            assert_eq!(RetryKind::parse(kind.name()), Some(kind));
        }
    }

    #[test]
    fn every_failure_class_has_a_next_try() {
        use RetryKind::*;
        for (provider, error, class, kind, refused) in [
            (Provider::Youtube, "HTTP Error 429: Too Many Requests", "adaptive_youtube_cooldown", Blocked, true),
            (Provider::Youtube, "Sign in to confirm you are not a bot", "adaptive_youtube_cooldown", Blocked, true),
            (Provider::Youtube, "PO Token is required", "youtube_po_provider_unavailable", Local, false),
            (Provider::Youtube, "login required to view this playlist", "authentication_required_or_invalid", SignIn, false),
            (Provider::Youtube, "Private video", "content_unavailable_or_private", Unavailable, false),
            (Provider::Youtube, "Unable to download API page: HTTP Error 404: Not Found", "unknown", Unavailable, false),
            (Provider::Youtube, "ffmpeg not found", "storage_or_local_tool", Local, false),
            (Provider::Youtube, "connection reset", "network_transient", Soon, false),
            (Provider::Youtube, "something new", "unknown", Soon, false),
            (Provider::Instagram, "challenge_required", "challenge_checkpoint", Challenge, true),
            (Provider::Instagram, "LoginRequiredException", "authentication", SignIn, true),
            (Provider::Instagram, "Could not read the browser cookie database", "authentication", SignIn, false),
            (Provider::Instagram, "429 Please wait a few minutes", "rate_limit", Blocked, true),
            (Provider::Instagram, "Source incomplete: reels: repeated cursor", "index_incomplete", Soon, false),
            (Provider::Tiktok, "Source incomplete: TikTok page of video 74295429 was empty", "index_incomplete", Soon, false),
            (Provider::Tiktok, "Source incomplete: TikTok HTTP Error 429: Too Many Requests", "ip_rate_block", Blocked, true),
            (Provider::Instagram, "Unable to extract data", "extractor_regression", Soon, false),
            (Provider::Tiktok, "This account is private", "private_content", Unavailable, false),
            (Provider::Tiktok, "TikTok is requiring login for access", "session", SignIn, true),
            (Provider::Tiktok, "Your IP address: blocked your IP", "ip_rate_block", Blocked, true),
            (Provider::Tiktok, "invalid device_id", "device_app_api", Soon, false),
            (Provider::Tiktok, "failed writing the file", "storage", Local, false),
            (Provider::Tiktok, "yt-dlp executable is missing", "local_tool", Local, false),
            (Provider::Tiktok, "profile not found", "content_unavailable", Unavailable, false),
            (Provider::Tiktok, "Private video", "content_unavailable", Unavailable, false),
            (Provider::Tiktok, "timed out", "network", Soon, false),
        ] {
            let failure = classify_failure(Some(provider), error);
            assert_eq!((failure.class, failure.kind, failure.refused), (class, kind, refused), "{error}");
            assert!(failure.kind.refresh_wait_ms(1) > 0);
        }
        let listed = classify_failure(Some(Provider::Youtube),
            "YouTube source index is incomplete: ERROR: [youtube] abc123DEF45: Video unavailable");
        assert_eq!((listed.kind, listed.attention), (Soon, None));
        assert_eq!(classify_failure(None, "HTTP 503").kind, Soon);
    }

    #[test]
    fn download_waits_end_in_a_weekly_try() {
        let hours = |kind: RetryKind| kind.download_waits_ms().iter().map(|wait| wait / HOUR_MS).collect::<Vec<_>>();
        assert_eq!(hours(RetryKind::Soon), [1, 6, 24, 72, 168]);
        assert_eq!(hours(RetryKind::Local), [1, 6, 24, 72, 168]);
        assert_eq!(hours(RetryKind::Unavailable), [24, 72, 168]);
        assert_eq!(hours(RetryKind::SignIn), [6, 24, 72, 168]);
    }

    #[test]
    fn stored_classes_map_to_the_kind_a_new_failure_would_get() {
        for error in ["HTTP Error 429", "login required", "Private video", "ffmpeg not found", "timed out", "PO Token"] {
            let failure = classify_youtube_failure(error);
            assert_eq!(kind_of_stored_class(failure.class), failure.kind, "{error}");
        }
        for (service, error) in [
            ("instagram", "checkpoint"), ("instagram", "unauthorized"), ("tiktok", "ip block"),
            ("tiktok", "private profile"), ("tiktok", "disk full"), ("instagram", "graphql error"),
        ] {
            let failure = classify_provider_failure(service, error);
            assert_eq!(kind_of_stored_class(failure.class), failure.kind, "{error}");
        }
    }

    #[test]
    fn spread_is_stable_and_bounded() {
        assert_eq!(spread_ms("a", 60_000), spread_ms("a", 60_000));
        assert_ne!(spread_ms("a", i64::MAX), spread_ms("b", i64::MAX));
        assert!((0..500).all(|seed| (0..180_000).contains(&spread_ms(&seed.to_string(), 180_000))));
        assert_eq!(spread_ms("a", 0), 0);
    }
}
