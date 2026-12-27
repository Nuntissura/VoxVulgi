//! The address guard in the resolver (decision guard, VV-0367-TD-025): an IP-literal host is classified without a
//! lookup; a name is looked up by the inner resolver only when the policy allows names, and the whole answer set is
//! checked with `address_guard::validate_answers`; any refusal refuses the whole lookup; only checked addresses are
//! returned (no second lookup, no rebinding window). ureq 3.2.0 calls the resolver only without a proxy (`run.rs`),
//! and `client::build_agent` sets no proxy.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use address_guard::{validate_answers, AnswerPolicy};
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;

use crate::DNS_ANSWERS;

/// Fixtures permit only their loopback sockets. Live profiles allow public names and addresses without exceptions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressPolicy {
    pub permit: Vec<SocketAddr>,
    pub names: bool,
    pub public: bool,
}

/// One refused lookup: the host as requested, the refused address (0.0.0.0 when no address was looked up) and the
/// rule id (`address_guard`'s, or `name_lookup_off` and `live_off`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardRefusal {
    pub host: String,
    pub address: IpAddr,
    pub rule: String,
}

impl fmt::Display for GuardRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "address refused: {} ({}, rule {})", self.host, self.address, self.rule)
    }
}

impl std::error::Error for GuardRefusal {}

impl GuardRefusal {
    /// The refusal inside a ureq error this resolver returned.
    pub fn from_error(error: &ureq::Error) -> Option<&GuardRefusal> {
        match error {
            ureq::Error::Other(inner) => inner.downcast_ref::<GuardRefusal>(),
            _ => None,
        }
    }
}

pub struct GuardedResolver {
    policy: AddressPolicy,
    inner: Option<Box<dyn Resolver>>,
}

impl fmt::Debug for GuardedResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardedResolver").field("policy", &self.policy).field("inner", &self.inner.is_some()).finish()
    }
}

impl GuardedResolver {
    /// `inner` resolves names when the policy allows them (None: ureq's DefaultResolver).
    pub fn new(policy: AddressPolicy, inner: Option<Box<dyn Resolver>>) -> Self {
        GuardedResolver { policy, inner }
    }

    pub fn policy(&self) -> &AddressPolicy {
        &self.policy
    }

    /// Before any lookup: `Ok(Some(ip))` for an allowed IP literal, `Ok(None)` for a name the policy lets the inner
    /// resolver look up; a refusal otherwise. `host` may carry IPv6 brackets.
    pub fn check_host(&self, host: &str, port: u16) -> Result<Option<IpAddr>, GuardRefusal> {
        let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        if let Ok(ip) = bare.parse::<IpAddr>() {
            self.check_answers(host, Some(ip), port, &[SocketAddr::new(ip, port)])?;
            return Ok(Some(ip));
        }
        if !self.policy.names {
            return Err(refusal(host, IpAddr::V4(Ipv4Addr::UNSPECIFIED), "name_lookup_off"));
        }
        Ok(None)
    }

    /// The whole answer set for a request to `port`: at most 16 answers, every one on `port`, equal to the literal
    /// when the host is one, and allowed or exactly a permitted socket address; with public addresses off, only
    /// permitted socket addresses pass (`live_off`).
    pub fn check_answers(&self, host: &str, literal: Option<IpAddr>, port: u16, answers: &[SocketAddr]) -> Result<(), GuardRefusal> {
        let policy = AnswerPolicy { max_answers: DNS_ANSWERS, permit: self.policy.permit.clone() };
        validate_answers(literal, port, answers, &policy).map_err(|r| refusal(host, r.address, r.rule))?;
        if !self.policy.public {
            if let Some(answer) = answers.iter().find(|a| !self.policy.permit.contains(a)) {
                return Err(refusal(host, answer.ip(), "live_off"));
            }
        }
        Ok(())
    }
}

fn refusal(host: &str, address: IpAddr, rule: &str) -> GuardRefusal {
    GuardRefusal { host: host.to_string(), address, rule: rule.to_string() }
}

impl Resolver for GuardedResolver {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let host = uri.host().ok_or(ureq::Error::HostNotFound)?;
        let port = match (uri.port_u16(), uri.scheme_str()) {
            (Some(port), _) => port,
            (None, Some("http")) => 80,
            (None, Some("https")) => 443,
            _ => return Err(ureq::Error::BadUri(format!("no port for {host}"))),
        };
        let refused = |r: GuardRefusal| ureq::Error::Other(Box::new(r));
        let mut out = self.empty();
        if let Some(ip) = self.check_host(host, port).map_err(refused)? {
            out.push(SocketAddr::new(ip, port));
            return Ok(out);
        }
        let answers = match &self.inner {
            Some(inner) => inner.resolve(uri, config, timeout)?,
            None => DefaultResolver::default().resolve(uri, config, timeout)?,
        };
        self.check_answers(host, None, port, &answers).map_err(refused)?;
        for answer in answers.iter() {
            out.push(*answer);
        }
        Ok(out)
    }
}
