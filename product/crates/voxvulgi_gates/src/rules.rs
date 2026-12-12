//! URL rules (VV-0367-TD-024, TD-026, TD-031): parsing with the url crate, host names and keys, provider hosts and
//! the redirect decision.

use url::Url;

/// interface.gates.refused_domains with their pointers.
pub const SUBSCRIPTION_POINTER: &str = "add the account as a subscription";
pub const OUT_OF_REACH_POINTER: &str = "out of reach in this version";
pub const SUBSCRIPTION_DOMAINS: [&str; 15] = [
    "youtube.com", "youtu.be", "ytimg.com", "googlevideo.com", "ggpht.com", "instagram.com", "cdninstagram.com", "fbcdn.net",
    "tiktok.com", "tiktokcdn.com", "tiktokcdn-us.com", "tiktokcdn-eu.com", "tiktokv.com", "ibyteimg.com", "byteimg.com",
];
pub const OUT_OF_REACH_DOMAINS: [&str; 6] = ["x.com", "twitter.com", "twimg.com", "weibo.com", "weibo.cn", "sinaimg.cn"];

/// An http or https URL with a host and no user info, parsed by the url crate.
pub fn parse(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let fine = matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|h| !h.is_empty())
        && url.username().is_empty() && url.password().is_none();
    fine.then_some(url)
}

/// The host lowercased with one trailing dot removed.
pub fn host_name(url: &Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    Some(host.strip_suffix('.').map(str::to_string).unwrap_or(host))
}

/// Lowercase host with one trailing dot removed, plus ':<port>' when not the scheme default.
pub fn host_key(url: &Url) -> Option<String> {
    let host = host_name(url)?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// The pointer when `host` (already lowercased, trailing dot removed) is a provider host or one of its image servers.
pub fn refused_domain(host: &str) -> Option<&'static str> {
    let hit = |list: &[&str]| list.iter().any(|d| host == *d || host.strip_suffix(d).is_some_and(|rest| rest.ends_with('.')));
    if hit(&SUBSCRIPTION_DOMAINS) {
        Some(SUBSCRIPTION_POINTER)
    } else if hit(&OUT_OF_REACH_DOMAINS) {
        Some(OUT_OF_REACH_POINTER)
    } else {
        None
    }
}

/// The skip sentence of a provider host.
pub fn provider_sentence(host: &str, pointer: &str) -> String {
    format!("Sourcebook does not fetch {host}: {pointer}.")
}

/// A redirect answer's statuses (with a Location).
pub fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// The target of redirect number `hop` from `from` to `location` (relative resolved against `from`), or the refusal
/// sentence: past `hops` hops, not http(s), or https to http. The host is judged by the caller after the provider
/// list and the guard (`same_host`).
pub fn redirect(from: &Url, location: &str, hop: usize, hops: usize) -> Result<Url, String> {
    if hop > hops {
        return Err(format!("more than {hops} redirects"));
    }
    let mut next = from.join(location.trim()).map_err(|_| "a redirect to a link that cannot be read".to_string())?;
    next.set_fragment(None);
    let next = parse(next.as_str()).ok_or_else(|| "a redirect to a link that is not http or https".to_string())?;
    if from.scheme() == "https" && next.scheme() == "http" {
        return Err("a redirect from https to http".to_string());
    }
    Ok(next)
}

/// Same host: the same host key, so the same host name with both ports the schemes' defaults (http to https) too.
pub fn same_host(a: &Url, b: &Url) -> bool {
    host_key(a).is_some() && host_key(a) == host_key(b)
}
