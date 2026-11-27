//! Cookies read from the in-app sign-in window, turned into the session text the saved-session
//! paths already accept. Nothing here stores, logs or returns a cookie in an error.

use std::collections::HashSet;

use super::{
    format_netscape_cookie_records, is_youtube_cookie_domain, normalize_cookie_domain,
    normalize_cookie_name, normalize_cookie_path_value, normalize_cookie_value, now_ms,
    NetscapeCookieRecord,
};
use crate::{EngineError, Result};

/// A service the operator signs into inside the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInProvider {
    Youtube,
    Instagram,
    Tiktok,
}

impl SignInProvider {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "youtube" => Some(Self::Youtube),
            "instagram" => Some(Self::Instagram),
            "tiktok" => Some(Self::Tiktok),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Youtube => "youtube",
            Self::Instagram => "instagram",
            Self::Tiktok => "tiktok",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Youtube => "YouTube",
            Self::Instagram => "Instagram",
            Self::Tiktok => "TikTok",
        }
    }

    /// The page the sign-in window opens.
    pub fn sign_in_url(self) -> &'static str {
        match self {
            Self::Youtube => "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fwww.youtube.com%2F",
            Self::Instagram => "https://www.instagram.com/accounts/login/",
            Self::Tiktok => "https://www.tiktok.com/login",
        }
    }

    /// The URL whose cookies make up the saved session.
    pub fn cookie_url(self) -> &'static str {
        match self {
            Self::Youtube => "https://www.youtube.com/",
            Self::Instagram => "https://www.instagram.com/",
            Self::Tiktok => "https://www.tiktok.com/",
        }
    }

    /// A page without scripts to rest on before the cookies are read. YouTube rotates the account
    /// cookies of a tab that keeps a YouTube page open, so yt-dlp's export guide reads them from
    /// robots.txt and then closes the window.
    pub fn settle_url(self) -> Option<&'static str> {
        match self {
            Self::Youtube => Some("https://www.youtube.com/robots.txt"),
            Self::Instagram | Self::Tiktok => None,
        }
    }

    fn owns(self, domain: &str) -> bool {
        let host = domain.trim_start_matches('.');
        let under = |site: &str| host == site || host.ends_with(&format!(".{site}"));
        match self {
            Self::Youtube => is_youtube_cookie_domain(domain),
            Self::Instagram => under("instagram.com"),
            Self::Tiktok => under("tiktok.com"),
        }
    }

    fn signed_in(self, names: &HashSet<&str>) -> bool {
        let any = |wanted: &[&str]| wanted.iter().any(|name| names.contains(name));
        match self {
            Self::Youtube => {
                any(&["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID"])
                    && any(&["SID", "__Secure-1PSID", "__Secure-3PSID"])
            }
            Self::Instagram => any(&["sessionid"]),
            Self::Tiktok => any(&["sessionid", "sid_tt"]),
        }
    }
}

/// One cookie as the sign-in window's cookie store reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInWindowCookie {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub secure: bool,
    pub http_only: bool,
    /// Unix seconds; 0 for a session cookie.
    pub expires_unix: i64,
}

/// Netscape cookie text of the signed-in session: the provider's own unexpired cookies. Fails when
/// the window is not signed in, so a guest session is never saved as an account.
pub fn sign_in_window_session(provider: SignInProvider, cookies: Vec<SignInWindowCookie>) -> Result<String> {
    let now_secs = (now_ms() / 1000).max(0);
    let records: Vec<NetscapeCookieRecord> = cookies
        .into_iter()
        .filter_map(|cookie| {
            // The window's cookie API drops the leading dot that tells a domain cookie from a
            // host-only one, so every cookie is written as a domain cookie of its host.
            let host = normalize_cookie_domain(&cookie.domain)?;
            let domain = format!(".{}", host.trim_start_matches('.'));
            let value = normalize_cookie_value(&cookie.value)?;
            let expires = cookie.expires_unix.max(0);
            if !provider.owns(&domain) || value.is_empty() || (expires != 0 && expires < now_secs)
                || cookie.name.chars().chain(value.chars()).any(char::is_control)
            {
                return None;
            }
            let path = normalize_cookie_path_value(Some(&cookie.path));
            Some(NetscapeCookieRecord {
                include_subdomains: true,
                domain,
                path: if path.starts_with('/') && !path.chars().any(char::is_control) { path } else { "/".into() },
                secure: cookie.secure,
                expires,
                name: normalize_cookie_name(&cookie.name)?,
                value,
                http_only: cookie.http_only,
            })
        })
        .collect();
    let names: HashSet<&str> = records.iter().map(|record| record.name.as_str()).collect();
    if !provider.signed_in(&names) {
        return Err(EngineError::InstallFailed(format!(
            "The sign-in window is not signed in to {} yet. Finish signing in there, then save again.",
            provider.label()
        )));
    }
    format_netscape_cookie_records(&records)
        .ok_or_else(|| EngineError::InstallFailed("The sign-in window holds no session cookies".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(domain: &str, name: &str, value: &str, http_only: bool, expires_unix: i64) -> SignInWindowCookie {
        SignInWindowCookie {
            domain: domain.into(), path: "/".into(), name: name.into(), value: value.into(),
            secure: true, http_only, expires_unix,
        }
    }

    #[test]
    fn a_signed_in_youtube_window_becomes_youtube_only_netscape_text() {
        let far = (now_ms() / 1000) + 86_400;
        let text = sign_in_window_session(SignInProvider::Youtube, vec![
            cookie("youtube.com", "SID", "sid_fixture", false, far),
            cookie("youtube.com", "__Secure-3PAPISID", "api_fixture", false, far),
            cookie(".youtube.com", "LOGIN_INFO", "login_fixture", true, far),
            cookie("www.youtube.com", "PREF", "pref_fixture", false, 0),
            cookie(".google.com", "SID", "google_fixture", false, far),
            cookie(".youtube.com", "OLD", "expired_fixture", false, 1),
            cookie(".youtube.com", "BAD", "tab\tvalue", false, far),
        ]).unwrap();
        assert!(text.starts_with("# Netscape HTTP Cookie File\n"));
        assert!(text.contains(&format!(".youtube.com\tTRUE\t/\tTRUE\t{far}\tSID\tsid_fixture\n")));
        assert!(text.contains(&format!("#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t{far}\tLOGIN_INFO\tlogin_fixture\n")));
        assert!(text.contains(".www.youtube.com\tTRUE\t/\tTRUE\t0\tPREF\tpref_fixture\n"));
        for absent in ["google_fixture", "expired_fixture", "tab\tvalue"] {
            assert!(!text.contains(absent), "{absent}");
        }
        // The saved-session path accepts exactly this text.
        let saved = crate::jobs::normalize_youtube_auth_cookie_for_storage(Some(text.clone())).unwrap().unwrap();
        assert!(saved.contains("sid_fixture") && saved.contains("login_fixture"));
    }

    #[test]
    fn a_guest_window_is_refused_without_naming_a_cookie_value() {
        let far = (now_ms() / 1000) + 86_400;
        for (provider, cookies) in [
            (SignInProvider::Youtube, vec![cookie(".youtube.com", "VISITOR_INFO1_LIVE", "guest_fixture", true, far)]),
            (SignInProvider::Youtube, vec![cookie(".youtube.com", "SID", "half_fixture", false, far)]),
            (SignInProvider::Instagram, vec![cookie(".instagram.com", "csrftoken", "guest_fixture", false, far)]),
            (SignInProvider::Instagram, vec![cookie(".instagram.com", "sessionid", "", true, far)]),
            (SignInProvider::Tiktok, vec![cookie(".tiktok.com", "ttwid", "guest_fixture", true, far)]),
            (SignInProvider::Tiktok, vec![]),
        ] {
            let error = sign_in_window_session(provider, cookies).unwrap_err().to_string();
            assert!(error.contains("not signed in"), "{error}");
            assert!(!error.contains("fixture"), "{error}");
        }
    }

    #[test]
    fn instagram_and_tiktok_sessions_keep_only_their_own_site() {
        let far = (now_ms() / 1000) + 86_400;
        let instagram = sign_in_window_session(SignInProvider::Instagram, vec![
            cookie(".instagram.com", "sessionid", "ig_session", true, far),
            cookie(".instagram.com", "csrftoken", "ig_csrf", false, far),
            cookie(".facebook.com", "c_user", "fb_fixture", false, far),
            cookie(".notinstagram.com", "sessionid", "other_fixture", true, far),
        ]).unwrap();
        assert!(instagram.contains("ig_session") && instagram.contains("ig_csrf"));
        assert!(!instagram.contains("fb_fixture") && !instagram.contains("other_fixture"));
        let tiktok = sign_in_window_session(SignInProvider::Tiktok, vec![
            cookie(".tiktok.com", "sid_tt", "tt_session", true, far),
            cookie("www.tiktok.com", "msToken", "tt_token", false, far),
            cookie(".google.com", "SID", "google_fixture", false, far),
        ]).unwrap();
        assert!(tiktok.contains("tt_session") && tiktok.contains("tt_token"));
        assert!(!tiktok.contains("google_fixture"));
        // The TikTok saved-session import accepts exactly this text.
        let imported = super::super::surreal_tiktok::import_session(&tiktok).unwrap();
        assert!(imported.contains("tt_session") && imported.contains("tt_token"));
        // So does the Instagram one.
        let saved = crate::jobs::normalize_auth_cookie(Some(instagram.clone())).unwrap().unwrap();
        assert!(saved.contains("ig_session") && saved.contains("ig_csrf"));
        assert_eq!(SignInProvider::parse("tiktok"), Some(SignInProvider::Tiktok));
        assert_eq!(SignInProvider::parse("facebook"), None);
    }
}
