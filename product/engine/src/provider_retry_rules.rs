//! When a failed refresh or download is tried again (operator rule 2026-11-25: everything is tried
//! again, at the latest after a restart; only what the operator removed, canceled or stopped is
//! not). Pure rules: nothing here reads a store or the network.

use std::sync::OnceLock;

use regex::Regex;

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
    pub(crate) const ALL: [Self; 6] = [Self::Soon, Self::Local, Self::Unavailable, Self::Blocked, Self::SignIn, Self::Challenge];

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
            Self::Unavailable => &[DAY_MS, 3 * DAY_MS, WEEK_MS, 4 * WEEK_MS],
            Self::SignIn => &[6 * HOUR_MS, DAY_MS, 3 * DAY_MS, WEEK_MS],
            Self::Blocked => &[HOUR_MS],
            Self::Challenge => &[DAY_MS],
        }
    }
}

impl RetryKind {
    /// Beyond this a stored next try of a download is no real one. The backlog enters over a week,
    /// and a refusal waits for the end of the provider wait.
    pub(crate) fn longest_download_wait_ms(self) -> i64 {
        let waits = self.download_waits_ms();
        waits[waits.len() - 1].max(WEEK_MS) + HOUR_MS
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
        DownloaderOutcomeClass::Unknown if names_storage(&plain_text(error)) => ProviderFailure::new(
            DownloaderOutcomeClass::StorageOrLocalTool.as_str(), RetryKind::Local,
            Some("A folder could not be written, or a download tool is missing or damaged.")),
        // yt-dlp's words for a video that is gone or that this account and country never get.
        DownloaderOutcomeClass::Unknown if !error.contains("index is incomplete") && [
            "this video is not available", "not made this video available in your country", "has been removed by the uploader",
            "has been removed for violating", "associated with this video has been terminated", "available to this channel's members",
            "requires payment", "no longer available because",
        ].iter().any(|needle| plain_text(error).contains(needle)) => ProviderFailure::new(
            DownloaderOutcomeClass::ContentUnavailableOrPrivate.as_str(), RetryKind::Unavailable,
            Some("YouTube says this is unavailable or private.")),
        _ => ProviderFailure::new(class.as_str(), RetryKind::Soon, None),
    }
}

/// What the tools say, without what the text only quotes: addresses, file paths of a traceback and
/// account names can contain any word.
fn plain_text(error: &str) -> String {
    static QUOTED: OnceLock<Regex> = OnceLock::new();
    let quoted = QUOTED.get_or_init(|| Regex::new(concat!(
        r#"https?://[^\s"']+|file "[^"]*", line \d+|[a-z]:\\[^\s"']+|\\\\[^\s"']+"#,
        r#"|\bprofile [a-z0-9_.]+ (?:does not exist|seems to exist)|@[a-z0-9_.]+"#,
    )).expect("fixed pattern"));
    quoted.replace_all(&error.to_ascii_lowercase(), |found: &regex::Captures| {
        if found[0].ends_with("does not exist") { " profile does not exist" } else { " " }
    }).into_owned()
}

/// Whether the text holds `token` as a word of its own: a name like `my_challenge_required_fan`
/// does not hold `challenge_required`.
fn has_token(text: &str, token: &str) -> bool {
    let part_of_name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
    text.match_indices(token).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(part_of_name)
            && !text[at + token.len()..].chars().next().is_some_and(part_of_name)
    })
}

/// The HTTP status a text reports, not any number in it.
fn http_status(text: &str) -> Option<u16> {
    static STATUS: OnceLock<Regex> = OnceLock::new();
    let status = STATUS.get_or_init(|| Regex::new(concat!(
        r"\bhttp(?: error| response error| status(?: code)?)?[ :=]+([45]\d\d)\b|\bstatus(?: code)?[ :=]+([45]\d\d)\b",
        r"|\b([45]\d\d) (?:bad request|unauthorized|forbidden|not found|gone|too many requests|internal server error|bad gateway|service unavailable|gateway time)",
        r"|\b(429)(?:: | please wait)",
    )).expect("fixed pattern"));
    let found = status.captures(text)?;
    (1..=4).find_map(|group| found.get(group)).and_then(|status| status.as_str().parse().ok())
}

/// A folder that could not be written or reached.
fn names_storage(text: &str) -> bool {
    [
        "no space left", "not enough space", "disk full", "access is denied", "permission denied", "failed writing",
        "storage is unreachable", "storage probe was too slow", "storage stopped answering", "download folder is not responding",
        "download folder unreachable", "root alias target is currently unavailable", "network path was not found",
        "network name cannot be found", "network name is no longer available", "cannot find the path specified",
        "cannot find the drive", "device is not ready",
    ].iter().any(|needle| text.contains(needle))
}

/// A tool of VoxVulgi that is missing or damaged.
fn names_local_tool(text: &str) -> bool {
    static TOOL: OnceLock<Regex> = OnceLock::new();
    TOOL.get_or_init(|| Regex::new(concat!(
        r"\bexternal tool (?:is )?missing\b|\bis not installed\b|\bprovider version drift\b|\bpython was not found\b|\bpython runtime is missing\b",
        r"|\bfailed with all available executables\b|\byt-dlp executable\b|\byt-dlp (?:was )?not found\b|\b(?:ffmpeg|ffprobe)\b",
    )).expect("fixed pattern")).is_match(text)
}

pub(crate) fn classify_provider_failure(service: &str, error: &str) -> ProviderFailure {
    let text = plain_text(error);
    let status = http_status(&text);
    let contains_any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    const INSTAGRAM_SIGN_IN: &str = "Instagram asks for a sign-in. Reconnect Instagram in Options.";
    const TIKTOK_SIGN_IN: &str = "TikTok asks for a sign-in. Choose a signed-in browser for this subscription.";
    // The provider's own refusal comes first: a source that could not be listed completely often
    // stopped at one. What the provider says about one post or one profile is no refusal.
    if service == "instagram" {
        // instaloader 4.15.3: `400 Bad Request - "fail" status, message "challenge_required" ...`.
        let tokens = |tokens: &[&str]| tokens.iter().any(|token| has_token(&text, token));
        if tokens(&["challenge_required", "checkpoint_required", "consent_required"]) || contains_any(&["checkpoint required", "requires a checkpoint"]) {
            return ProviderFailure::refusal("challenge_checkpoint", RetryKind::Challenge,
                "Instagram asks for a security check. Open Instagram in your browser and finish the check.");
        }
        // `401 Unauthorized - "fail" status, message "Please wait a few minutes ..."` is a block.
        if status == Some(429)
            || tokens(&["feedback_required"]) || contains_any(&["please wait a few minutes", "too many requests", "was rate limited"])
        {
            return ProviderFailure::refusal("rate_limit", RetryKind::Blocked, "Instagram refuses requests for now.");
        }
        if contains_any(&["from a private instagram profile", "private but not followed"]) {
            return ProviderFailure::new("private_content", RetryKind::Unavailable,
                Some("This Instagram profile is private. It needs a signed-in account that follows it."));
        }
        // Said by VoxVulgi before any request.
        if contains_any(&["login required: select authenticated access", "login required: provide a cookie header inside", "login required: reconnect this subscription"]) {
            return ProviderFailure::new("authentication", RetryKind::SignIn, Some(INSTAGRAM_SIGN_IN));
        }
        if status == Some(401) || tokens(&["login_required"]) || contains_any(&[
            "loginrequiredexception", "instagram login required", "login required to", "redirected to login page",
        ]) {
            return ProviderFailure::refusal("authentication", RetryKind::SignIn, INSTAGRAM_SIGN_IN);
        }
    } else if service == "tiktok" {
        // yt-dlp 2026.10.26, what it says about one profile or one post.
        if contains_any(&[
            "account is private", "account is likely either private", "account is either private",
        ]) {
            return ProviderFailure::new("private_content", RetryKind::Unavailable,
                Some("This TikTok profile is private. It needs a signed-in browser that can see it."));
        }
        if contains_any(&["do not have permission to view this post", "log into an account that has access"]) {
            return ProviderFailure::new("private_content", RetryKind::Unavailable,
                Some("This TikTok post is private. It needs a signed-in browser that can see it."));
        }
        // yt-dlp raises "is requiring login" only where one video's page sends it to /login.
        if contains_any(&["may not be comfortable for some audiences", "log in for access", "is requiring login for access"]) {
            return ProviderFailure::new("post_sign_in", RetryKind::SignIn,
                Some("TikTok shows this post only to a signed-in account."));
        }
        if text.contains("ip address is blocked from accessing this post") {
            return ProviderFailure::new("content_unavailable", RetryKind::Unavailable,
                Some("TikTok does not give this post out here. It may be gone."));
        }
        if status == Some(401) {
            return ProviderFailure::refusal("session", RetryKind::SignIn, TIKTOK_SIGN_IN);
        }
        if status == Some(429) || text.contains("too many requests") {
            return ProviderFailure::refusal("ip_rate_block", RetryKind::Blocked, "TikTok refuses requests for now.");
        }
        if contains_any(&["different device_id", "no working app info is available", "keeps sending the same page"]) {
            return ProviderFailure::new("device_app_api", RetryKind::Soon,
                Some("TikTok did not accept how VoxVulgi asks for videos. A newer yt-dlp usually fixes this."));
        }
    }
    if error.contains("Source incomplete") || error.contains("Publication dates unresolved") {
        return ProviderFailure::new("index_incomplete", RetryKind::Soon,
            Some("Not every post of this source could be listed yet."));
    }
    // A cookie problem found before any request says nothing about the provider.
    if service == "instagram" && contains_any(&["cookie database", "browser session could not be imported", "could not read the isolated instagram subscription session", "saved instagram session"]) {
        return ProviderFailure::new("authentication", RetryKind::SignIn, Some(INSTAGRAM_SIGN_IN));
    }
    if service == "tiktok" && contains_any(&["cookie database", "cookies database", "could not copy chrome cookie", "failed to decrypt", "tiktok saved session", "tiktok login required for isolated trial"]) {
        return ProviderFailure::new("session", RetryKind::SignIn, Some(TIKTOK_SIGN_IN));
    }
    if names_storage(&text) {
        return ProviderFailure::new("storage", RetryKind::Local,
            Some("The folder could not be written. Check the drive or network folder."));
    }
    if status.is_some_and(|status| status >= 500 || status == 408) || contains_any(&[
        "timed out", "timeout", "name resolution", "getaddrinfo", "failed to resolve", "connection reset", "connection refused",
        "connection aborted", "connection was forcibly closed", "network is unreachable", "network error", "temporarily unavailable",
        "incomplete read", "more expected",
    ]) {
        return ProviderFailure::new("network", RetryKind::Soon, None);
    }
    if names_local_tool(&text) {
        return ProviderFailure::new("local_tool", RetryKind::Local,
            Some("A download tool of VoxVulgi is missing or damaged. See Diagnostics."));
    }
    if matches!(status, Some(404 | 410)) || contains_any(&[
        "does not exist", "not available", "unsupported url", "private video", "video is private", "post is private",
        "profile not found", "post not found", "video unavailable", "returned none", "has been deleted", "was deleted", "has been removed",
    ]) {
        return ProviderFailure::new("content_unavailable", RetryKind::Unavailable,
            Some("The profile or file could not be found. It may be gone or private."));
    }
    if contains_any(&["unable to extract", "unable to solve js challenge", "unexpected response from webpage request",
        "graphql response did not contain", "invalid structured output", "no structured output"]) {
        return ProviderFailure::new("extractor_regression", RetryKind::Soon,
            Some("The site could not be read. A newer download tool usually fixes this."));
    }
    ProviderFailure::new("unknown", RetryKind::Soon, None)
}

/// The kind of a stored failure class, for rows that failed before the kind was stored.
pub(crate) fn kind_of_stored_class(class: &str) -> RetryKind {
    match class {
        "adaptive_youtube_cooldown" | "rate_limited" | "rate_limit" | "ip_rate_block" => RetryKind::Blocked,
        "challenge_checkpoint" => RetryKind::Challenge,
        "authentication" | "session" | "post_sign_in" | "authentication_required_or_invalid" => RetryKind::SignIn,
        "private_content" | "content_unavailable" | "content_unavailable_or_private" => RetryKind::Unavailable,
        "storage" | "subscription_settings" | "local_tool" | "storage_or_local_tool" | "youtube_po_provider_unavailable"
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
            // instaloader 4.15.3 and its enumerator, word for word.
            (Provider::Instagram, "Instagram provider failed: {\"error\": \"400 Bad Request - \\\"fail\\\" status, message \\\"challenge_required\\\" when accessing https://i.instagram.com/api/v1/feed/\", \"type\": \"AbortDownloadException\"}", "challenge_checkpoint", Challenge, true),
            (Provider::Instagram, "Login: Checkpoint required. Point your browser to https://www.instagram.com/challenge/ - follow the instructions, then retry.", "challenge_checkpoint", Challenge, true),
            (Provider::Instagram, "Instagram requires a checkpoint in the supplied trial session", "challenge_checkpoint", Challenge, true),
            (Provider::Instagram, "401 Unauthorized - \"fail\" status, message \"Please wait a few minutes before you try again.\" when accessing https://www.instagram.com/graphql/query", "rate_limit", Blocked, true),
            (Provider::Instagram, "429 Too Many Requests when accessing https://www.instagram.com/api/v1/users/web_profile_info/?username=x", "rate_limit", Blocked, true),
            (Provider::Instagram, "400 Bad Request - \"fail\" status, message \"feedback_required\" when accessing https://x", "rate_limit", Blocked, true),
            (Provider::Instagram, "Redirected to login page. Use --login or --load-cookies.", "authentication", SignIn, true),
            (Provider::Instagram, "401 Unauthorized - \"fail\" status, message \"login_required\" when accessing https://x", "authentication", SignIn, true),
            (Provider::Instagram, "Source incomplete: Instagram capability enumeration failed: reels: LoginRequiredException: Login required to access reels from a private Instagram profile", "private_content", Unavailable, false),
            (Provider::Instagram, "Instagram login required: reconnect this subscription in the isolated profile", "authentication", SignIn, false),
            (Provider::Instagram, "LoginRequiredException: Instagram login required: supply a valid cookie header in the isolated trial profile", "authentication", SignIn, true),
            // The enumerator's messages since 2026-11-28 (VV-0355-TD-033), as the provider error passes them on.
            (Provider::Instagram, "Instagram provider failed: LoginRequiredException: Instagram login required: Instagram answered the sign-in check with HTTP 403. Sign in to Instagram in Options again.", "authentication", SignIn, true),
            (Provider::Instagram, "Instagram provider failed: LoginRequiredException: Instagram login required: Instagram says the saved sign-in is not signed in. Sign in to Instagram in Options again.", "authentication", SignIn, true),
            (Provider::Instagram, "Instagram provider failed: RuntimeError: Instagram session verification was rate limited", "rate_limit", Blocked, true),
            (Provider::Tiktok, "TikTok login required for isolated trial: provide a valid TikTok cookie file in this trial profile", "session", SignIn, false),
            // A word in a name, an address or a path decides nothing.
            (Provider::Instagram, "ProfileNotExistsException: Profile challenge_accepted does not exist.", "content_unavailable", Unavailable, false),
            (Provider::Instagram, "Profile checkpoint_required does not exist.", "content_unavailable", Unavailable, false),
            (Provider::Instagram, "404 Not Found when accessing https://www.instagram.com/challenge_required/?x=429", "content_unavailable", Unavailable, false),
            (Provider::Instagram, "Traceback: File \"C:\\VoxVulgi\\python\\instaloader\\instaloadercontext.py\", line 429, in get_json", "unknown", Soon, false),
            (Provider::Instagram, "503 Service Unavailable when accessing https://www.instagram.com/", "network", Soon, false),
            (Provider::Instagram, "10 bytes read, 429 more expected", "network", Soon, false),
            // yt-dlp 2026.10.26, word for word.
            (Provider::Tiktok, "ERROR: [TikTok] 7: This post may not be comfortable for some audiences. Log in for access. Use --cookies-from-browser or --cookies for the authentication.", "post_sign_in", SignIn, false),
            (Provider::Tiktok, "ERROR: [TikTok] 7: You do not have permission to view this post. Log into an account that has access. Use --cookies-from-browser or --cookies for the authentication.", "private_content", Unavailable, false),
            (Provider::Tiktok, "ERROR: [tiktok:user] someone: This user's account is private. Log into an account that has access", "private_content", Unavailable, false),
            (Provider::Tiktok, "This user's account is likely either private or all of their videos are private. Log into an account that has access", "private_content", Unavailable, false),
            (Provider::Tiktok, "Your IP address is blocked from accessing this post", "content_unavailable", Unavailable, false),
            (Provider::Tiktok, "Video not available, status code 10204", "content_unavailable", Unavailable, false),
            (Provider::Tiktok, "ERROR: [TikTok] 7: TikTok is requiring login for access to this content", "post_sign_in", SignIn, false),
            (Provider::Tiktok, "ERROR: [TikTok] 7: Unable to download webpage: HTTP Error 401: Unauthorized", "session", SignIn, true),
            (Provider::Instagram, "Fetching posts of my_challenge_required_fan: 404 Not Found", "content_unavailable", Unavailable, false),
            (Provider::Instagram, "JSON Query to graphql/query: profile_checkpoint_required.x has no posts; feedback_required_club; login_required2 timed out", "network", Soon, false),
            (Provider::Instagram, "Login error: \"fail\" status, message \"login_required\".", "authentication", SignIn, true),
            (Provider::Tiktok, "Unable to download webpage: HTTP Error 429: Too Many Requests", "ip_rate_block", Blocked, true),
            (Provider::Tiktok, "@sign_in_please: Unable to extract universal data for rehydration", "extractor_regression", Soon, false),
            (Provider::Tiktok, "https://www.tiktok.com/@pythonprogramming/video/7: something new", "unknown", Soon, false),
            (Provider::Tiktok, "Unable to download webpage: HTTP Error 503: Service Unavailable", "network", Soon, false),
            (Provider::Tiktok, "storage is unreachable while checking canonical media: Z:\\x", "storage", Local, false),
            (Provider::Tiktok, "io error: The network path was not found. (os error 53)", "storage", Local, false),
            (Provider::Tiktok, "external tool is missing: ffmpeg", "local_tool", Local, false),
            (Provider::Youtube, "external tool is missing: ffmpeg", "storage_or_local_tool", Local, false),
            (Provider::Youtube, "download folder is not responding", "storage_or_local_tool", Local, false),
            (Provider::Youtube, "Sign in to confirm your age. This video may be inappropriate for some users. #robots", "authentication_required_or_invalid", SignIn, false),
            (Provider::Youtube, "ERROR: [youtube] a: HTTP Error 404: Not Found; please report this issue on https://github.com/yt-dlp/yt-dlp/issues", "unknown", Unavailable, false),
            (Provider::Youtube, "ERROR: [youtube] a: The uploader has not made this video available in your country", "content_unavailable_or_private", Unavailable, false),
            (Provider::Tiktok, "This account is private", "private_content", Unavailable, false),
            (Provider::Tiktok, "TikTok is requiring login for access", "post_sign_in", SignIn, false),
            (Provider::Tiktok, "TikTok API keeps sending the same page. Try again with a different device_id", "device_app_api", Soon, false),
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
        assert_eq!(hours(RetryKind::Unavailable), [24, 72, 168, 672], "gone videos are asked about rarely");
        assert_eq!(hours(RetryKind::SignIn), [6, 24, 72, 168]);
    }

    #[test]
    fn stored_classes_map_to_the_kind_a_new_failure_would_get() {
        for error in ["HTTP Error 429", "login required", "Private video", "ffmpeg not found", "timed out", "PO Token"] {
            let failure = classify_youtube_failure(error);
            assert_eq!(kind_of_stored_class(failure.class), failure.kind, "{error}");
        }
        for (service, error) in [
            ("instagram", "checkpoint_required"), ("instagram", "401 Unauthorized"), ("tiktok", "HTTP Error 429"),
            ("tiktok", "this account is private"), ("tiktok", "Log in for access"), ("tiktok", "disk full"), ("instagram", "graphql error"),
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
