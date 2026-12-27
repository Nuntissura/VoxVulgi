//! URL rules (VV-0367-TD-024, TD-026, TD-031): parsing with the url crate, host names and keys, provider hosts and
//! the redirect decision.

use url::Url;

/// interface.gates.refused_domains with their pointers (the lists live in `voxvulgi_kernel::domains`, WP-0373).
pub use voxvulgi_kernel::domains::{provider_sentence, refused_domain, OUT_OF_REACH_DOMAINS, OUT_OF_REACH_POINTER, SUBSCRIPTION_DOMAINS, SUBSCRIPTION_POINTER};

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
