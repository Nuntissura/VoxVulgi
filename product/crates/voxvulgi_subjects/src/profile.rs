//! Profile links and source keys (lead decision sources-and-links; VV-0361-TD-010).
//!
//! A profile link is the canonical text of one source, mirroring the engine's own identity rule
//! (`youtube_subscription_source_identity`), so what the engine treats as one subscription is one
//! source: `youtube:playlist/<id>`, `youtube:@<handle>[/<section>][?k=v&...]`,
//! `youtube:channel/<id>[/<section>]`, `youtube:c/<name>`, `youtube:user/<name>`,
//! `instagram:<username>[/<path>]`, `tiktok:@<username>`, `image:<normalised URL>`, else
//! `<service>:raw:<trimmed URL>`. The source key is the first 32 hex characters of the SHA-256 of
//! the link, the same in every profile.
//!
//! WP-0373 (VV-0373-TD-002): sources added by an agent or the operator have the services `site`
//! (`site:<scheme>://<host>`), `page` and `video` (`<service>:<scheme>://<host><path>[?query]`),
//! see [`added_link`]; [`site_key`] is the key of the site a link is on.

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

/// The services of sources added by `sourcebook.source.add` beside the accounts (WP-0373).
pub const ADDED_SERVICES: [&str; 3] = ["site", "page", "video"];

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

/// WP-0373: the link of an added source of `service` (`site`, `page` or `video`) for an http or
/// https URL: host lowercased with one trailing dot removed, a default port, the fragment and
/// every `utm_*` parameter dropped, path and the rest of the query as written; a `site` link is
/// its scheme and host only. None: another service, not http or https, user info, white space or a
/// control character in the link, or a host with characters outside ASCII letters, digits, dots
/// and hyphens.
pub fn added_link(service: &str, url: &str) -> Option<ProfileLink> {
    if !ADDED_SERVICES.contains(&service) {
        return None;
    }
    let parsed = Url::parse_plain(url)?;
    let mut link = format!("{service}:{}://{}", parsed.scheme, parsed.host_key()?);
    if service != "site" {
        link.push_str(&parsed.path);
        let kept: Vec<&str> = parsed.query.as_deref().unwrap_or("").split('&')
            .filter(|pair| !pair.is_empty() && !pair.split('=').next().unwrap_or("").to_ascii_lowercase().starts_with("utm_")).collect();
        if !kept.is_empty() {
            link.push('?');
            link.push_str(&kept.join("&"));
        }
    }
    Some(ProfileLink { service: service.to_owned(), link, profile_id: None })
}

/// WP-0373 (VV-0373-TD-004): the site key of an http or https URL, by the rule of the host gate's
/// key (`voxvulgi_gates::host_key`): the lowercase host with one trailing dot removed, plus
/// `:<port>` when the port is not the scheme's default. None as for [`added_link`].
pub fn site_key(url: &str) -> Option<String> {
    Url::parse_plain(url)?.host_key()
}

/// The site key of a source: of the URL in a `site`, `page`, `video` or `image` profile link.
pub fn site_key_of(service: &str, profile_link: &str) -> Option<String> {
    if !ADDED_SERVICES.contains(&service) && service != "image" {
        return None;
    }
    site_key(profile_link.strip_prefix(service)?.strip_prefix(':')?)
}

/// The host (lowercase, one trailing dot removed) and the path segments of an http or https URL
/// without user info or a port (how an account link is read, WP-0373).
pub fn host_and_segments(url: &str) -> Option<(String, Vec<String>)> {
    let parsed = Url::parse_plain(url)?;
    let host = parsed.host_key().filter(|_| parsed.port.is_none())?;
    Some((host, parsed.segments().into_iter().map(str::to_owned).collect()))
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

    /// A trimmed URL without white space or a control character, parsed.
    fn parse_plain(text: &str) -> Option<Url> {
        let text = text.trim();
        if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return None;
        }
        Url::parse(text)
    }

    /// The host gate's key of this URL: host[:port], None with user info, a host that is not plain
    /// ASCII labels joined by single dots (after one trailing dot is removed) or a port that is
    /// not a number up to 65535. A host whose last label is a number (all digits, or `0x…`) is an
    /// IPv4 address to the fetch client, which also reads short, hex and octal forms as one
    /// (`2130706433`, `127.1`, `0x7f.0.0.1`); such a host is None unless it is four decimal labels
    /// of 0 to 255 without a leading zero, so the key here is the gate's key of the same link.
    fn host_key(&self) -> Option<String> {
        let host = self.host.strip_suffix('.').unwrap_or(&self.host);
        let plain = host.split('.').all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-') && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        if !plain || self.userinfo {
            return None;
        }
        let labels: Vec<&str> = host.split('.').collect();
        let number = |label: &str| label.bytes().all(|b| b.is_ascii_digit()) || label.starts_with("0x");
        let octet = |label: &&str| label.bytes().all(|b| b.is_ascii_digit()) && (*label == "0" || !label.starts_with('0')) && label.parse::<u8>().is_ok();
        if labels.last().is_some_and(|last| number(*last)) && !(labels.len() == 4 && labels.iter().all(octet)) {
            return None;
        }
        let Some(port) = &self.port else { return Some(host.to_owned()) };
        let port: u16 = port.parse().ok()?;
        let default = if self.scheme == "https" { 443 } else { 80 };
        Some(if port == default { host.to_owned() } else { format!("{host}:{port}") })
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
    fn wp0373_added_links_and_site_keys() {
        let added = |service: &str, url: &str| added_link(service, url).map(|l| l.link);
        for (service, url, want) in [
            ("site", "HTTPS://Fan.Example.COM:443/gallery/1?page=2#top", "site:https://fan.example.com"),
            ("site", "http://fan.example.com.", "site:http://fan.example.com"),
            ("site", "http://localhost:8080/a", "site:http://localhost:8080"),
            ("page", "https://Fan.Example.com/Gallery/Summer?utm_source=x&page=2&UTM_medium=y#frag", "page:https://fan.example.com/Gallery/Summer?page=2"),
            ("page", "https://fan.example.com/a?utm_campaign=z", "page:https://fan.example.com/a"),
            ("page", "https://fan.example.com", "page:https://fan.example.com/"),
            ("page", "http://127.0.0.1:0080/p", "page:http://127.0.0.1/p"),
            ("video", "https://www.youtube.com/watch?v=abc&utm_source=share", "video:https://www.youtube.com/watch?v=abc"),
            ("video", " https://tv.example.com/v/1 ", "video:https://tv.example.com/v/1"),
        ] {
            assert_eq!(added(service, url).as_deref(), Some(want), "{service} {url}");
        }
        for (service, url) in [
            ("page", "ftp://fan.example.com/a"), ("page", "fan.example.com/a"), ("page", "https://user:pw@fan.example.com/a"), ("page", "https://fan.example.com/a b"),
            ("site", "https://\u{D55C}\u{AD6D}.example/"), ("site", "https://fan_site.example/"), ("site", "https://fan.example.com:99999/"), ("youtube", "https://fan.example.com/"),
            ("page", "https://[::1]/a"), ("page", "https:///a"),
            // an empty label, a dot left after the one trailing dot, a label that starts or ends with a hyphen
            ("site", "https://fan..example.com/"), ("site", "https://fan.example.com../"), ("site", "https://.fan.example.com/"), ("page", "https://../a"),
            ("site", "https://-fan.example.com/"), ("site", "https://fan-.example.com/"),
        ] {
            assert_eq!(added(service, url), None, "{service} {url}");
        }
        // the same page with tracking parameters or another host case is one source; a site and its page are two
        assert_eq!(source_key(&added("page", "https://FAN.example.com/a?utm_source=x").unwrap()), source_key(&added("page", "https://fan.example.com/a#x").unwrap()));
        assert_ne!(source_key(&added("site", "https://fan.example.com/").unwrap()), source_key(&added("page", "https://fan.example.com/").unwrap()));
        // site keys: the host gate's rule (www. is kept, a default port is dropped)
        for (url, want) in [("https://WWW.Example.com/a", "www.example.com"), ("http://example.com:80/", "example.com"), ("https://example.com:8443/x", "example.com:8443"), ("http://example.com./", "example.com")] {
            assert_eq!(site_key(url).as_deref(), Some(want), "{url}");
        }
        // a host the fetch client would read as an IPv4 address is a key only in its one plain form
        for (url, want) in [("http://127.0.0.1:8080/a", "127.0.0.1:8080"), ("http://127.0.0.1./", "127.0.0.1"), ("https://0.0.0.0/", "0.0.0.0"), ("https://255.255.255.255/", "255.255.255.255"),
            ("http://1.2.3.4.:80/x.", "1.2.3.4"), ("https://1.example.com/", "1.example.com"), ("https://example.com1/", "example.com1"), ("https://0xy.example/", "0xy.example"), ("https://4chan.example/", "4chan.example")] {
            assert_eq!(site_key(url).as_deref(), Some(want), "{url}");
        }
        for url in ["http://2130706433/", "http://2130706433:8080/a", "http://127.1/", "http://0x7f.0.0.1/", "http://0X7F.0.0.1/", "http://1.2.3.4.5/", "http://1.2.3/", "http://0177.0.0.1/", "http://127.0.0.01/",
            "http://256.1.1.1/", "http://fan.example.123/", "http://fan.0x10/", "http://0x/", "http://017700000001/"] {
            assert_eq!((site_key(url), added("page", url)), (None, None), "{url}");
        }
        assert_eq!(site_key_of("page", "page:https://fan.example.com/a").as_deref(), Some("fan.example.com"));
        assert_eq!(site_key_of("site", "site:http://localhost:8080").as_deref(), Some("localhost:8080"));
        assert_eq!(site_key_of("image", "image:https://img.example.com/g?page=2").as_deref(), Some("img.example.com"));
        assert_eq!((site_key_of("youtube", "youtube:@odd_youth"), site_key_of("x", "x:@name"), site_key_of("page", "site:https://a.example")), (None, None, None));
        assert_eq!(host_and_segments("https://X.com/Summer_Fan/media?lang=en"), Some(("x.com".to_owned(), vec!["Summer_Fan".to_owned(), "media".to_owned()])));
        assert_eq!(host_and_segments("https://x.com:8443/a"), None);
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
