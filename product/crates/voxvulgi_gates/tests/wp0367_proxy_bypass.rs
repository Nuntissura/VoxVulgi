//! WP-0367 A20 (decision http-client; review-1 minor 6): a child process with HTTP_PROXY, HTTPS_PROXY and ALL_PROXY
//! pointing at a counting listener, and NO_PROXY and no_proxy removed, requests 127.0.0.2 through the Sourcebook agent:
//! refused 'address refused', the proxy listener and the target log nothing. The same request through an agent built
//! with Config::default() reaches the proxy listener (so the test can see a bypass).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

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

fn run_child(phase: &str, proxy: SocketAddr, target: SocketAddr) -> String {
    let proxy_url = format!("http://{proxy}");
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["wp0367_proxy_child", "--exact", "--nocapture", "--test-threads=1"])
        .env("WP0367_PROXY_CHILD", phase)
        .env("WP0367_PROXY_TARGET", target.to_string())
        .env("HTTP_PROXY", &proxy_url)
        .env("HTTPS_PROXY", &proxy_url)
        .env("ALL_PROXY", &proxy_url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "child {phase} failed:\n{text}");
    text
}

#[test]
fn wp0367_proxy_env_does_not_bypass_guard() {
    let (proxy, proxy_count) = counting("127.0.0.1:0");
    let (target, target_count) = counting("127.0.0.2:0");
    let guarded = run_child("guarded", proxy, target);
    assert!(guarded.contains("CHILD guarded refused v4-loopback"), "{guarded}");
    assert_eq!((proxy_count.load(Ordering::SeqCst), target_count.load(Ordering::SeqCst)), (0, 0));
    let control = run_child("control", proxy, target);
    assert!(control.contains("CHILD control answered"), "{control}");
    assert!(proxy_count.load(Ordering::SeqCst) >= 1, "the control agent did not use the proxy");
    assert_eq!(target_count.load(Ordering::SeqCst), 0);
}

/// Runs only inside the child process the test above starts.
#[test]
fn wp0367_proxy_child() {
    let Ok(phase) = std::env::var("WP0367_PROXY_CHILD") else { return };
    assert!(std::env::var("HTTP_PROXY").is_ok() && std::env::var("NO_PROXY").is_err() && std::env::var("no_proxy").is_err());
    let target = std::env::var("WP0367_PROXY_TARGET").unwrap();
    let url = format!("http://{target}/x");
    if phase == "guarded" {
        let policy = AddressPolicy { permit: vec![], names: false, public: false };
        let error = build_agent(GuardedResolver::new(policy, None), &client_name("0.2.1")).get(&url).call().unwrap_err();
        let refusal = GuardRefusal::from_error(&error).expect("a guard refusal");
        println!("CHILD guarded refused {}", refusal.rule);
    } else {
        let agent = ureq::Agent::new_with_config(ureq::config::Config::default());
        let outcome = agent.get(&url).call().map(|r| r.status().as_u16());
        println!("CHILD control answered {outcome:?}");
    }
}
