//! The fixture origin list of `--surreal-sourcebook-fixture-origins` (decision fixture-host).

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

const REFUSAL: &str = "Sourcebook fixture origins must be 1 to 4 different http://127.0.0.1:<port>/ origins.";

/// One to four comma-separated origins, each exactly `http://127.0.0.1:<port>/` with port 1 to 65535, all different;
/// answers their socket addresses in the given order.
pub fn parse_fixture_origins(list: &str) -> Result<Vec<SocketAddr>, String> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for origin in list.split(',') {
        let port = origin
            .strip_prefix("http://127.0.0.1:")
            .and_then(|rest| rest.strip_suffix('/'))
            .filter(|digits| !digits.is_empty() && digits.len() <= 5 && digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0'))
            .and_then(|digits| digits.parse::<u16>().ok())
            .filter(|port| *port != 0)
            .ok_or_else(|| REFUSAL.to_string())?;
        let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
        if out.contains(&addr) {
            return Err(REFUSAL.to_string());
        }
        out.push(addr);
    }
    if out.is_empty() || out.len() > 4 {
        return Err(REFUSAL.to_string());
    }
    Ok(out)
}
