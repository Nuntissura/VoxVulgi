//! Profile links and source keys (lead decision sources-and-links; VV-0361-TD-010).
//!
//! A profile link is the canonical text of one source, mirroring the engine's own identity rule
//! (`youtube_subscription_source_identity`), so what the engine treats as one subscription is one
//! source: `youtube:playlist/<id>`, `youtube:@<handle>[/<section>][?k=v&...]`,
//! `youtube:channel/<id>[/<section>]`, `youtube:c/<name>`, `youtube:user/<name>`,
//! `instagram:<username>[/<path>]`, `tiktok:@<username>`, `image:<normalised URL>`, else
//! `<service>:raw:<trimmed URL>`. The source key is the first 32 hex characters of the SHA-256 of
//! the link, the same in every profile.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use voxvulgi_annotations::nfc_text;

/// The services whose subscriptions can be linked.
pub const SERVICES: [&str; 4] = ["youtube", "instagram", "tiktok", "image"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ProfileLink {
    pub service: String,
    pub link: String,
    /// The canonical profile id of an Instagram or TikTok subscription when known.
    pub profile_id: Option<String>,
}

/// The source key of a profile link: the first 32 lowercase hex characters of SHA-256 of its UTF-8
/// bytes.
pub fn source_key(link: &str) -> String {
    hex::encode(Sha256::digest(link.as_bytes()))[..32].to_owned()
}

/// The profile link of a subscription URL of `service` (decision sources-and-links).
pub fn profile_link(service: &str, url: &str, canonical_profile_id: Option<&str>) -> ProfileLink {
    let trimmed = url.trim();
    let parsed = Url::parse(trimmed);
    let link = parsed
        .as_ref()
        .and_then(|u| match service {
            "youtube" => youtube(u),
            "instagram" => instagram(u),
            "tiktok" => tiktok(u),
            "image" => Some(image(u)),
            _ => None,
        })
        .unwrap_or_else(|| format!("{service}:raw:{trimmed}"));
    let profile_id = canonical_profile_id
        .map(str::trim)
        .filter(|id| !id.is_empty() && matches!(service, "instagram" | "tiktok"))
        .map(str::to_owned);
    ProfileLink { service: service.to_owned(), link, profile_id }
}

/// The parts of an absolute http or https URL this module reads.
struct Url {
    scheme: String,
    host: String,
    /// An explicit port other than the scheme's default.
    port: Option<String>,
    userinfo: bool,
    path: String,
    query: Option<String>,
}

impl Url {
    fn parse(text: &str) -> Option<Url> {
        let (scheme, rest) = text.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let rest = rest.split('#').next().unwrap_or("");
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((_, hostport)) => (true, hostport),
            None => (false, authority),
        };
        let (host, port) = match hostport.rsplit_once(':') {
            Some((host, port)) if !host.contains(']') || hostport.ends_with(']') => (host, Some(port)),
            _ => (hostport, None),
        };
        if host.is_empty() || host.chars().any(|c| c.is_whitespace()) {
            return None;
        }
        let default = if scheme == "https" { "443" } else { "80" };
        let port = port.filter(|p| !p.is_empty() && *p != default).map(str::to_owned);
        if port.as_ref().is_some_and(|p| !p.bytes().all(|b| b.is_ascii_digit())) {
            return None;
        }
        let (path, query) = match tail.split_once('?') {
            Some((path, query)) => (path, Some(query.to_owned())),
            None => (tail, None),
        };
        let path = if path.is_empty() { "/".to_owned() } else { path.to_owned() };
        Some(Url { scheme, host: host.to_ascii_lowercase(), port, userinfo, path, query })
    }

    /// Path segments without the leading slash and one trailing slash.
    fn segments(&self) -> Vec<&str> {
        let path = self.path.strip_prefix('/').unwrap_or(&self.path);
        let path = path.strip_suffix('/').unwrap_or(path);
        if path.is_empty() {
            Vec::new()
        } else {
            path.split('/').collect()
        }
    }

    /// Query pairs as application/x-www-form-urlencoded reads them (as the engine's url crate).
    fn query_pairs(&self) -> Vec<(String, String)> {
        let Some(query) = &self.query else { return Vec::new() };
        query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|pair| {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                (form_decode(k), form_decode(v))
            })
            .collect()
    }
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decoding that refuses a broken escape or bytes that are not UTF-8 (as the engine's
/// `decode_youtube_channel_segment`).
fn percent_decode_strict(text: &str) -> Option<String> {
    if !text.contains('%') {
        return Some(text.to_owned());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_value(*bytes.get(i + 1)?)?;
            let lo = hex_value(*bytes.get(i + 2)?)?;
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Form decoding: `+` is a space; a broken escape stays as written; bytes that are not UTF-8 are
/// replaced (as url's `query_pairs`).
fn form_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => match (bytes.get(i + 1).copied().and_then(hex_value), bytes.get(i + 2).copied().and_then(hex_value)) {
                (Some(hi), Some(lo)) => {
                    out.push(hi * 16 + lo);
                    i += 3;
                }
                _ => {
                    out.push(b'%');
                    i += 1;
                }
            },
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `%`, `&`, `=`, `#`, `+` and white space as %XX, so a link's query reads back unambiguously.
fn query_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '%' | '&' | '=' | '#' | '+') || c.is_whitespace() {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn is_opaque_id(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// The engine's rule (`youtube_subscription_source_identity`) written as a link.
fn youtube(url: &Url) -> Option<String> {
    if !matches!(url.host.as_str(), "youtube.com" | "www.youtube.com" | "m.youtube.com") || url.port.is_some() || url.userinfo {
        return None;
    }
    let segments = url.segments();
    let first = *segments.first()?;
    if first == "playlist" && segments.len() == 1 {
        let lists: Vec<String> = url.query_pairs().into_iter().filter(|(k, _)| k == "list").map(|(_, v)| v).collect();
        return (lists.len() == 1 && is_opaque_id(&lists[0])).then(|| format!("youtube:playlist/{}", lists[0]));
    }
    let (route, rest) = if let Some(handle) = percent_decode_strict(first)?.strip_prefix('@') {
        if handle.is_empty() || !handle.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '\u{B7}')) {
            return None;
        }
        (format!("@{}", nfc_text(handle).to_ascii_lowercase()), &segments[1..])
    } else {
        let id = *segments.get(1)?;
        let route = match first {
            "channel" if is_opaque_id(id) => format!("channel/{id}"),
            "c" | "user" if !id.is_empty() => {
                let name = percent_decode_strict(id)?;
                if name.is_empty() || name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | '?' | '#')) {
                    return None;
                }
                format!("{first}/{name}")
            }
            _ => return None,
        };
        (route, &segments[2..])
    };
    if rest.len() > 1 {
        return None;
    }
    let section = rest.first().copied();
    if !matches!(section, None | Some("videos" | "shorts" | "streams" | "playlists" | "featured")) {
        return None;
    }
    let mut link = format!("youtube:{route}");
    if let Some(section) = section {
        link.push('/');
        link.push_str(section);
    }
    let query: Vec<String> = url
        .query_pairs()
        .into_iter()
        .filter(|(k, _)| !matches!(k.as_str(), "si" | "feature" | "app") && !k.starts_with("utm_"))
        .map(|(k, v)| format!("{}={}", query_encode(&k), query_encode(&v)))
        .collect();
    if !query.is_empty() {
        link.push('?');
        link.push_str(&query.join("&"));
    }
    Some(link)
}

fn instagram(url: &Url) -> Option<String> {
    if !matches!(url.host.as_str(), "instagram.com" | "www.instagram.com" | "m.instagram.com" | "instagr.am" | "www.instagr.am") || url.port.is_some() || url.userinfo {
        return None;
    }
    let segments = url.segments();
    let first = percent_decode_strict(segments.first()?)?;
    let user = first.strip_prefix('@').unwrap_or(&first);
    if user.is_empty() || matches!(user, "p" | "reel" | "reels" | "tv" | "stories" | "explore" | "accounts") || !user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_')) {
        return None;
    }
    let mut link = format!("instagram:{}", user.to_ascii_lowercase());
    for rest in &segments[1..] {
        link.push('/');
        link.push_str(rest);
    }
    Some(link)
}

fn tiktok(url: &Url) -> Option<String> {
    if !(url.host == "tiktok.com" || url.host.ends_with(".tiktok.com")) || url.port.is_some() || url.userinfo {
        return None;
    }
    let segments = url.segments();
    if segments.len() != 1 {
        return None;
    }
    let first = percent_decode_strict(segments[0])?;
    let user = first.strip_prefix('@')?;
    if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_')) {
        return None;
    }
    Some(format!("tiktok:@{}", user.to_ascii_lowercase()))
}

/// hsscrap `normalize_url`'s rule without its IDNA step: scheme and host lowercased, a default port
/// and the fragment dropped, path and query as written.
fn image(url: &Url) -> String {
    let mut out = format!("image:{}://{}", url.scheme, url.host);
    if let Some(port) = &url.port {
        out.push(':');
        out.push_str(port);
    }
    out.push_str(&url.path);
    if let Some(query) = &url.query {
        out.push('?');
        out.push_str(query);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(service: &str, url: &str) -> String {
        profile_link(service, url, None).link
    }

    #[test]
    fn wp0361_profile_link_table() {
        for (service, url, want) in [
            ("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts", "youtube:@odd_youth/shorts"),
            ("youtube", "http://www.youtube.com/@ODD_YOUTH/shorts", "youtube:@odd_youth/shorts"),
            ("youtube", "https://m.youtube.com/@odd_youth/shorts/", "youtube:@odd_youth/shorts"),
            ("youtube", "https://youtube.com/@ODD_YOUTH", "youtube:@odd_youth"),
            ("youtube", "HTTPS://WWW.YOUTUBE.COM:443/@ODD_YOUTH/videos#top", "youtube:@odd_youth/videos"),
            ("youtube", "https://www.youtube.com/@ODD_YOUTH/videos?si=abc&utm_source=x&feature=share&app=desktop", "youtube:@odd_youth/videos"),
            ("youtube", "https://www.youtube.com/@ODD_YOUTH/videos?view=0&sort=dd", "youtube:@odd_youth/videos?view=0&sort=dd"),
            ("youtube", "https://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/videos", "youtube:@\u{C740}\u{CC21}-summer/videos"),
            ("youtube", "https://www.youtube.com/@\u{C740}\u{CC21}-summer/videos", "youtube:@\u{C740}\u{CC21}-summer/videos"),
            ("youtube", "https://www.youtube.com/channel/UCabcDEF_123-x/streams", "youtube:channel/UCabcDEF_123-x/streams"),
            ("youtube", "https://www.youtube.com/c/OddYouth", "youtube:c/OddYouth"),
            ("youtube", "https://www.youtube.com/user/OddYouthOfficial/featured", "youtube:user/OddYouthOfficial/featured"),
            ("youtube", "http://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP", "youtube:playlist/PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP"),
            ("youtube", "https://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP&si=x", "youtube:playlist/PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP"),
            ("instagram", "https://www.instagram.com/Odd.Youth_Official/", "instagram:odd.youth_official"),
            ("instagram", "https://instagram.com/odd.youth_official?igsh=abc", "instagram:odd.youth_official"),
            ("instagram", "https://www.instagram.com/odd.youth_official/reels/", "instagram:odd.youth_official/reels"),
            ("instagram", "https://www.instagram.com/odd.youth_official/tagged", "instagram:odd.youth_official/tagged"),
            ("tiktok", "https://www.tiktok.com/@Odd.Youth?lang=en", "tiktok:@odd.youth"),
            ("tiktok", "https://tiktok.com/@odd.youth/", "tiktok:@odd.youth"),
            ("image", "HTTPS://Example.COM:443/Gallery/Summer?page=2#frag", "image:https://example.com/Gallery/Summer?page=2"),
            ("image", "http://example.com:8080/a/B", "image:http://example.com:8080/a/B"),
            ("image", "http://Example.com", "image:http://example.com/"),
        ] {
            assert_eq!(link(service, url), want, "{service} {url}");
        }
        // URLs the rules cannot read keep their text
        for (service, url) in [
            ("youtube", "https://youtu.be/abc"),
            ("youtube", "https://www.youtube.com/watch?v=abc"),
            ("youtube", "https://www.youtube.com/@ODD_YOUTH/community"),
            ("youtube", "https://www.youtube.com:8443/@ODD_YOUTH"),
            ("youtube", "https://www.youtube.com/playlist?list=a&list=b"),
            ("youtube", "https://www.youtube.com/@bad%ZZ"),
            ("youtube", "ftp://www.youtube.com/@ODD_YOUTH"),
            ("instagram", "https://www.instagram.com/p/Cabc/"),
            ("tiktok", "https://www.tiktok.com/@odd.youth/video/123"),
            ("image", "not a url"),
        ] {
            assert_eq!(link(service, url), format!("{service}:raw:{}", url.trim()), "{url}");
        }
        assert_eq!(link("youtube", "  https://youtu.be/abc  "), "youtube:raw:https://youtu.be/abc");
        // profile ids for Instagram and TikTok only
        assert_eq!(profile_link("instagram", "https://instagram.com/x", Some("12345")).profile_id.as_deref(), Some("12345"));
        assert_eq!(profile_link("tiktok", "https://tiktok.com/@x", Some(" ")).profile_id, None);
        assert_eq!(profile_link("youtube", "https://youtube.com/@x", Some("UC1")).profile_id, None);
        assert_eq!(profile_link("instagram", "https://instagram.com/x", None).service, "instagram");
    }

    #[test]
    fn wp0361_source_key_stable() {
        let key = source_key("youtube:@odd_youth/shorts");
        assert_eq!(key.len(), 32);
        assert!(crate::is_source_key(&key));
        assert_eq!(key, hex::encode(Sha256::digest(b"youtube:@odd_youth/shorts"))[..32]);
        assert_eq!(source_key("youtube:@odd_youth/shorts"), key, "the same link gives the same key in every profile");
        assert_ne!(source_key("youtube:@odd_youth/videos"), key);
        // the http and https rows of one channel are one source; shorts and videos are two
        let a = profile_link("youtube", "http://www.youtube.com/@ODD_YOUTH/shorts", None);
        let b = profile_link("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts", None);
        assert_eq!(source_key(&a.link), source_key(&b.link));
        let c = profile_link("youtube", "https://www.youtube.com/@ODD_YOUTH/videos", None);
        assert_ne!(source_key(&a.link), source_key(&c.link));
    }
}
