//! Hosts VoxVulgi never fetches (VV-0367-POLICY-017), with their pointer sentences. Moved here
//! from `voxvulgi_gates::rules` (WP-0373) so crates without the fetch client use the same lists;
//! `voxvulgi_gates::rules` re-exports them.

pub const SUBSCRIPTION_POINTER: &str = "add the account as a subscription";
pub const OUT_OF_REACH_POINTER: &str = "out of reach in this version";
pub const SUBSCRIPTION_DOMAINS: [&str; 15] = [
    "youtube.com", "youtu.be", "ytimg.com", "googlevideo.com", "ggpht.com", "instagram.com", "cdninstagram.com", "fbcdn.net",
    "tiktok.com", "tiktokcdn.com", "tiktokcdn-us.com", "tiktokcdn-eu.com", "tiktokv.com", "ibyteimg.com", "byteimg.com",
];
pub const OUT_OF_REACH_DOMAINS: [&str; 6] = ["x.com", "twitter.com", "twimg.com", "weibo.com", "weibo.cn", "sinaimg.cn"];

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0373_refused_domains_and_sentences() {
        assert_eq!(refused_domain("www.youtube.com"), Some(SUBSCRIPTION_POINTER));
        assert_eq!(refused_domain("x.com"), Some(OUT_OF_REACH_POINTER));
        assert_eq!(refused_domain("m.weibo.cn"), Some(OUT_OF_REACH_POINTER));
        assert_eq!(refused_domain("notyoutube.com"), None);
        assert_eq!(refused_domain("example.com"), None);
        assert_eq!(provider_sentence("x.com", OUT_OF_REACH_POINTER), "Sourcebook does not fetch x.com: out of reach in this version.");
    }
}
