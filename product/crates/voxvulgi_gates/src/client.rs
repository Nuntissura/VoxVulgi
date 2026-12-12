//! The Sourcebook agent (decision http-client, VV-0367-TD-023) and its fixed header set (decision client-name).

use std::time::Duration;

use ureq::unversioned::transport::DefaultConnector;
use ureq::Agent;

use crate::guard::GuardedResolver;

/// The fixed Accept header; User-Agent is the client name; ureq adds Host, Accept-Encoding and Connection.
pub const ACCEPT: &str = "text/html,application/xhtml+xml,image/avif,image/webp,image/*;q=0.8,*/*;q=0.5";
pub const TIMEOUT_GLOBAL: Duration = Duration::from_secs(30);
pub const TIMEOUT_RESOLVE: Duration = Duration::from_secs(10);

/// No proxy (environment proxies ignored, so the resolver checks every target), no automatic redirect (the 3xx
/// answer is returned), statuses as answers, 30 s per request, 10 s to resolve, the client name, no cookie store.
pub fn build_agent(resolver: GuardedResolver, client_name: &str) -> Agent {
    let config = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT_GLOBAL))
        .timeout_resolve(Some(TIMEOUT_RESOLVE))
        .user_agent(client_name)
        .accept(ACCEPT)
        .build();
    Agent::with_parts(config, DefaultConnector::new(), resolver)
}
