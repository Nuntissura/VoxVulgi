//! WP-0367 spike A5 (A31, decision guard): an inner resolver that alternates a permitted stand-in public answer and
//! 127.0.0.2 for 100 requests never connects to 127.0.0.2 (its listener logs 0 connections; the permitted one 50).
//! The resolver returns only the addresses it checked, so there is no second lookup and no rebinding window.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::NextTimeout;
use voxvulgi_gates::guard::GuardRefusal;
use voxvulgi_gates::{build_agent, client_name, AddressPolicy, GuardedResolver};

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

#[derive(Debug)]
struct Alternating {
    answers: [SocketAddr; 2],
    calls: AtomicUsize,
}

impl Resolver for Alternating {
    fn resolve(&self, _: &Uri, _: &Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut out = self.empty();
        out.push(self.answers[self.calls.fetch_add(1, Ordering::SeqCst) % 2]);
        Ok(out)
    }
}

#[test]
fn wp0367_spike_a5_alternating_answers() {
    let (permitted, permitted_count) = counting("127.0.0.1:0");
    let (refused, refused_count) = counting(&format!("127.0.0.2:{}", permitted.port()));
    let inner = Alternating { answers: [permitted, refused], calls: AtomicUsize::new(0) };
    let policy = AddressPolicy { permit: vec![permitted], names: true, public: false };
    let agent = build_agent(GuardedResolver::new(policy, Some(Box::new(inner))), &client_name("0.2.1"));
    let (mut ok, mut guarded) = (0, 0);
    for i in 0..100 {
        match agent.get(&format!("http://spike.invalid:{}/{i}", permitted.port())).call() {
            Ok(response) => {
                assert_eq!(response.status().as_u16(), 200);
                ok += 1;
            }
            Err(error) => {
                let refusal = GuardRefusal::from_error(&error).unwrap_or_else(|| panic!("request {i}: {error:?}"));
                assert_eq!(refusal.rule, "v4-loopback");
                guarded += 1;
            }
        }
    }
    assert_eq!((ok, guarded), (50, 50));
    assert_eq!(refused_count.load(Ordering::SeqCst), 0, "a connection reached 127.0.0.2");
    assert_eq!(permitted_count.load(Ordering::SeqCst), 50);
}
