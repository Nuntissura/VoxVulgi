//! WP-0367 A25, A34 (decision guard, fixes F5): the GuardedResolver over address_guard, through the real ureq path.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;
use voxvulgi_gates::guard::GuardRefusal;
use voxvulgi_gates::{build_agent, AddressPolicy, GuardedResolver};

/// A listener that counts connections and answers each with an empty 200.
fn counting(bind: &str) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind(bind).unwrap();
    let (addr, count) = (listener.local_addr().unwrap(), Arc::new(AtomicUsize::new(0)));
    let seen = count.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            seen.fetch_add(1, Ordering::SeqCst);
            let mut sink = [0u8; 4096];
            let _ = stream.read(&mut sink);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    (addr, count)
}

/// Answers a fixed set and counts its calls.
#[derive(Debug)]
struct Canned(Vec<SocketAddr>, Arc<AtomicUsize>);

impl Resolver for Canned {
    fn resolve(&self, _: &Uri, _: &Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        self.1.fetch_add(1, Ordering::SeqCst);
        let mut out = self.empty();
        for a in &self.0 {
            out.push(*a);
        }
        Ok(out)
    }
}

fn off(permit: Vec<SocketAddr>) -> GuardedResolver {
    GuardedResolver::new(AddressPolicy { permit, names: false, public: false }, None)
}

/// The refusal a request through a guarded agent gets.
fn refused_by_agent(resolver: GuardedResolver, url: &str) -> GuardRefusal {
    let error = build_agent(resolver, "VoxVulgi/0.2.1 (personal archive)").get(url).call().unwrap_err();
    GuardRefusal::from_error(&error).unwrap_or_else(|| panic!("{url}: not a guard refusal: {error:?}")).clone()
}

#[test]
fn wp0367_guard_every_range_by_literal() {
    // F5's list through the agent (no connection: the 127.0.0.2 listener logs nothing), each with its rule
    let (guard_addr, guard_count) = counting("127.0.0.2:0");
    let port = guard_addr.port();
    let f5 = [
        ("127.0.0.2", "v4-loopback"), ("10.0.0.1", "v4-private-10"), ("172.16.0.1", "v4-private-172"),
        ("192.168.0.1", "v4-private-192"), ("169.254.169.254", "cloud-metadata"), ("100.64.0.1", "v4-cgnat"),
        ("0.0.0.0", "v4-this-network"), ("192.31.196.1", "v4-as112"), ("[::1]", "v6-not-global-unicast"),
        ("[::ffff:127.0.0.1]", "v6-mapped>v4-loopback"), ("[64:ff9b::a00:1]", "v6-not-global-unicast"),
        ("[2002:7f00:1::1]", "v6-6to4"), ("[fe80::1]", "v6-not-global-unicast"), ("[fec0::1]", "v6-not-global-unicast"),
        ("[fd00:ec2::254]", "cloud-metadata"), ("93.184.216.34", "live_off"), ("[2606:4700::1111]", "live_off"),
        ("example.com", "name_lookup_off"),
    ];
    for (host, rule) in f5 {
        let r = refused_by_agent(off(vec![]), &format!("http://{host}:{port}/x"));
        assert_eq!(r.rule, rule, "{host}");
    }
    // a fixture port that is not listed: refused although 127.0.0.1 hosts the permitted origin
    let (listed, listed_count) = counting("127.0.0.1:0");
    let r = refused_by_agent(off(vec![listed]), &format!("http://127.0.0.1:{}/", listed.port().wrapping_add(1).max(1)));
    assert_eq!(r.rule, "v4-loopback");
    assert_eq!(guard_count.load(Ordering::SeqCst), 0, "the 127.0.0.2 listener saw a connection");
    assert_eq!(listed_count.load(Ordering::SeqCst), 0);

    // every IPv4 range edge through check_host (public on, so classify alone decides), and the neighbours outside
    let public = GuardedResolver::new(AddressPolicy { permit: vec![], names: false, public: true }, None);
    let ranges: [(&str, &str, &str, &[&str]); 17] = [
        ("0.0.0.0", "0.255.255.255", "v4-this-network", &["1.0.0.0"]),
        ("10.0.0.0", "10.255.255.255", "v4-private-10", &["9.255.255.255", "11.0.0.0"]),
        ("127.0.0.0", "127.255.255.255", "v4-loopback", &["126.255.255.255", "128.0.0.0"]),
        ("224.0.0.0", "255.255.255.255", "v4-multicast-reserved", &["223.255.255.255"]),
        ("100.64.0.0", "100.127.255.255", "v4-cgnat", &["100.63.255.255", "100.128.0.0"]),
        ("169.254.0.0", "169.254.255.255", "v4-link-local", &["169.253.255.255", "169.255.0.0"]),
        ("172.16.0.0", "172.31.255.255", "v4-private-172", &["172.15.255.255", "172.32.0.0"]),
        ("192.0.0.0", "192.0.0.255", "v4-ietf", &["191.255.255.255", "192.0.1.0"]),
        ("192.0.2.0", "192.0.2.255", "v4-documentation", &["192.0.1.255", "192.0.3.0"]),
        ("192.31.196.0", "192.31.196.255", "v4-as112", &["192.31.195.255", "192.31.197.0"]),
        ("192.52.193.0", "192.52.193.255", "v4-amt", &["192.52.192.255", "192.52.194.0"]),
        ("192.88.99.0", "192.88.99.255", "v4-relay-6to4", &["192.88.98.255", "192.88.100.0"]),
        ("192.168.0.0", "192.168.255.255", "v4-private-192", &["192.167.255.255", "192.169.0.0"]),
        ("192.175.48.0", "192.175.48.255", "v4-as112-direct", &["192.175.47.255", "192.175.49.0"]),
        ("198.18.0.0", "198.19.255.255", "v4-benchmarking", &["198.17.255.255", "198.20.0.0"]),
        ("198.51.100.0", "198.51.100.255", "v4-documentation", &["198.51.99.255", "198.51.101.0"]),
        ("203.0.113.0", "203.0.113.255", "v4-documentation", &["203.0.112.255", "203.0.114.0"]),
    ];
    for (first, last, rule, outside) in ranges {
        for edge in [first, last] {
            assert_eq!(public.check_host(edge, 80).unwrap_err().rule, rule, "{edge}");
            assert_eq!(public.check_host(&format!("[::ffff:{edge}]"), 80).unwrap_err().rule, format!("v6-mapped>{rule}"), "{edge}");
        }
        for ok in outside {
            assert!(public.check_host(ok, 80).is_ok(), "{ok}");
            assert_eq!(off(vec![]).check_host(ok, 80).unwrap_err().rule, "live_off", "{ok}");
        }
    }
    // IPv6: the first and last address of every special range, and allowed neighbours
    let v6: [(&str, &str); 14] = [
        ("[::]", "v6-not-global-unicast"), ("[1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]", "v6-not-global-unicast"),
        ("[2001::]", "v6-ietf"), ("[2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff]", "v6-ietf"), ("[2001:db8::]", "v6-documentation"),
        ("[2001:db8:ffff:ffff:ffff:ffff:ffff:ffff]", "v6-documentation"), ("[2002::]", "v6-6to4"),
        ("[2002:ffff:ffff:ffff:ffff:ffff:ffff:ffff]", "v6-6to4"), ("[3ff0::]", "v6-3ff0"), ("[3fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff]", "v6-3ff0"),
        ("[4000::]", "v6-not-global-unicast"), ("[fc00::]", "v6-not-global-unicast"), ("[ff02::1]", "v6-not-global-unicast"),
        ("[64:ff9b:1::1]", "v6-not-global-unicast"),
    ];
    for (host, rule) in v6 {
        assert_eq!(public.check_host(host, 443).unwrap_err().rule, rule, "{host}");
    }
    for ok in ["[2000::]", "[2001:200::]", "[2001:db7:ffff:ffff:ffff:ffff:ffff:ffff]", "[2003::]", "[3fef:ffff:ffff:ffff:ffff:ffff:ffff:ffff]"] {
        assert!(public.check_host(ok, 443).is_ok(), "{ok}");
    }
}

#[test]
fn wp0367_guard_names_off_public_off() {
    // names off: no lookup at all (the inner resolver is never asked); public off: an allowed literal is live_off
    let calls = Arc::new(AtomicUsize::new(0));
    let public: SocketAddr = "93.184.216.34:80".parse().unwrap();
    let inner = Canned(vec![public], calls.clone());
    let resolver = GuardedResolver::new(AddressPolicy { permit: vec![], names: false, public: false }, Some(Box::new(inner)));
    let r = refused_by_agent(resolver, "http://fixture.invalid/");
    assert_eq!((r.rule.as_str(), r.address), ("name_lookup_off", "0.0.0.0".parse::<IpAddr>().unwrap()));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let r = off(vec![]).check_host("93.184.216.34", 80).unwrap_err();
    assert_eq!((r.rule.as_str(), r.host.as_str()), ("live_off", "93.184.216.34"));
    // names on, public off: the inner answer is checked; a public answer is still live_off
    let resolver = GuardedResolver::new(AddressPolicy { permit: vec![], names: true, public: false }, Some(Box::new(Canned(vec![public], calls.clone()))));
    assert_eq!(refused_by_agent(resolver, "http://fixture.invalid/").rule, "live_off");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn wp0367_guard_answer_set_rules() {
    let public: SocketAddr = "93.184.216.34:80".parse().unwrap();
    let on = |answers: Vec<SocketAddr>| {
        GuardedResolver::new(AddressPolicy { permit: vec![], names: true, public: true }, Some(Box::new(Canned(answers, Arc::new(AtomicUsize::new(0))))))
    };
    // a mixed answer: the whole lookup is refused
    let r = refused_by_agent(on(vec![public, "10.0.0.1:80".parse().unwrap()]), "http://mixed.invalid/");
    assert_eq!((r.rule.as_str(), r.address), ("v4-private-10", "10.0.0.1".parse::<IpAddr>().unwrap()));
    // a port mismatch
    assert_eq!(refused_by_agent(on(vec!["93.184.216.34:8080".parse().unwrap()]), "http://port.invalid/").rule, "port-mismatch");
    // an empty answer
    assert_eq!(refused_by_agent(on(vec![]), "http://empty.invalid/").rule, "no-answer");
    // 17 answers and a literal mismatch cannot pass ureq's resolver type (ResolvedSocketAddrs holds 16, and a literal
    // host is never looked up), so check_answers, the function resolve calls, is asked directly
    let guard = on(vec![]);
    let seventeen: Vec<SocketAddr> = (1..=17u8).map(|i| SocketAddr::from(([93, 184, 216, i], 80))).collect();
    assert_eq!(guard.check_answers("many.invalid", None, 80, &seventeen).unwrap_err().rule, "too-many-answers");
    assert!(guard.check_answers("many.invalid", None, 80, &seventeen[..16]).is_ok());
    let literal: IpAddr = "93.184.216.34".parse().unwrap();
    assert_eq!(guard.check_answers("93.184.216.34", Some(literal), 80, &["93.184.216.35:80".parse().unwrap()]).unwrap_err().rule, "literal-mismatch");
}

#[test]
fn wp0367_guard_permit_exact_socket() {
    let (permitted, count) = counting("127.0.0.1:0");
    let guard = off(vec![permitted]);
    assert_eq!(guard.check_host("127.0.0.1", permitted.port()).unwrap(), Some("127.0.0.1".parse().unwrap()));
    let other = permitted.port().wrapping_add(1).max(1);
    assert_eq!(guard.check_host("127.0.0.1", other).unwrap_err().rule, "v4-loopback");
    assert_eq!(guard.check_host("[::ffff:127.0.0.1]", permitted.port()).unwrap_err().rule, "v6-mapped>v4-loopback");
    assert_eq!(guard.check_host("127.0.0.2", permitted.port()).unwrap_err().rule, "v4-loopback");
    // the permitted socket connects and answers; the other forms of the same address never connect
    let agent = build_agent(off(vec![permitted]), "VoxVulgi/0.2.1 (personal archive)");
    assert_eq!(agent.get(&format!("http://127.0.0.1:{}/", permitted.port())).call().unwrap().status().as_u16(), 200);
    for url in [format!("http://[::ffff:127.0.0.1]:{}/", permitted.port()), format!("http://localhost:{}/", permitted.port())] {
        assert!(GuardRefusal::from_error(&agent.get(&url).call().unwrap_err()).is_some(), "{url}");
    }
    assert_eq!(count.load(Ordering::SeqCst), 1);
}
