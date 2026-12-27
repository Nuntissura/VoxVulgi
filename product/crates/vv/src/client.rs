//! WP-0366 read client (VV-0366-TD-018, VV-0366-TD-019): finds VoxVulgi on this computer, checks
//! that it is VoxVulgi with the same data folder, and sends one command as a seat. The only vv
//! source with a socket: one hand-written HTTP/1.1 exchange over a TcpStream to 127.0.0.1, with
//! no name lookup. It writes nothing to the console and keeps the seat key in memory only; the key
//! comes from the seat file alone and the port from agent_bridge_port.txt alone.

use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Timeouts: the GET routes 3 s, /agent/command 10 s.
pub const GET_LIMIT: Duration = Duration::from_secs(3);
pub const POST_LIMIT: Duration = Duration::from_secs(10);
/// A page read may wait for its turn at the site before each paced request of a redirect chain.
pub const READ_PAGE_LIMIT: Duration = Duration::from_secs(45);
const SEAT_SCHEMA: &str = "voxvulgi.agent_seat.v1";
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 8 * 1024 * 1024;

/// A failure found by vv itself; agent.rs maps each to one of the eight errors.
#[derive(Debug, PartialEq)]
pub enum Fault {
    /// Neither --seat nor VV_SEAT.
    NoSeat,
    /// The seat file is missing, unreadable, not a seat file or another seat's file.
    SeatFile,
    /// Neither --root, VOXVULGI_AGENT_HEADLESS_BASE_DIR nor APPDATA.
    NoRoot,
    /// No readable port number in the data folder.
    NoPortFile(PathBuf),
    /// The port does not connect.
    NoConnection(u16),
    /// The health or capabilities answer did not come (or was not 200) within 3 s.
    NotAnswering(u16),
    /// The health body was not exactly {"status":"ok"}.
    NotVoxVulgi(u16),
    /// The capabilities profile_root names another folder than the data folder.
    OtherRoot(u16),
    /// An answer cut short, without a status line or without Content-Length.
    CutShort,
    /// No complete answer within the time limit.
    Late,
}

/// One HTTP answer: its status code and its body text.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub body: String,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

fn given(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// The data folder and where it came from: --root, else VOXVULGI_AGENT_HEADLESS_BASE_DIR, else
/// <APPDATA>/com.voxvulgi.voxvulgi. `env` reads one environment variable (tests pass their own).
pub fn find_root(flag: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> Option<(PathBuf, &'static str)> {
    if let Some(root) = given(flag.map(str::to_owned)) {
        return Some((PathBuf::from(root), "--root"));
    }
    if let Some(root) = given(env("VOXVULGI_AGENT_HEADLESS_BASE_DIR")) {
        return Some((PathBuf::from(root), "VOXVULGI_AGENT_HEADLESS_BASE_DIR"));
    }
    given(env("APPDATA")).map(|appdata| (Path::new(&appdata).join("com.voxvulgi.voxvulgi"), "APPDATA"))
}

/// The seat name: --seat, else VV_SEAT.
pub fn find_seat(flag: Option<&str>, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    given(flag.map(str::to_owned)).or_else(|| given(env("VV_SEAT")))
}

/// interface.vv.profile_root_check: \\?\UNC\ becomes \\, a leading \\?\ goes, trailing separators
/// go, and Windows compares without letter case.
pub fn normalise(path: &str) -> String {
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    };
    let path = path.trim_end_matches(['\\', '/']);
    if cfg!(windows) { path.to_lowercase() } else { path.to_owned() }
}

/// The data folder (canonicalised) and the app's profile_root are the same folder.
pub fn same_root(root: &Path, profile_root: &str) -> bool {
    std::fs::canonicalize(root).is_ok_and(|canonical| normalise(&canonical.to_string_lossy()) == normalise(profile_root))
}

/// The port from <root>/agent_bridge_port.txt (one integer).
pub fn read_port(root: &Path) -> Result<u16, Fault> {
    let path = root.join("agent_bridge_port.txt");
    std::fs::read_to_string(&path).ok().and_then(|text| text.trim().parse::<u16>().ok()).filter(|port| *port != 0).ok_or(Fault::NoPortFile(path))
}

/// The seat key from <root>/agent_seats/<seat>.json, whose schema and seat must match.
pub fn read_key(root: &Path, seat: &str) -> Result<String, Fault> {
    let named = seat.len() >= 2 && seat.len() <= 31 && seat.starts_with(|c: char| c.is_ascii_lowercase()) && seat.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !named {
        return Err(Fault::SeatFile);
    }
    let text = std::fs::read_to_string(root.join("agent_seats").join(format!("{seat}.json"))).map_err(|_| Fault::SeatFile)?;
    let file: Value = serde_json::from_str(&text).map_err(|_| Fault::SeatFile)?;
    if file["schema"].as_str() != Some(SEAT_SCHEMA) || file["seat"].as_str() != Some(seat) {
        return Err(Fault::SeatFile);
    }
    file["seat_key"].as_str().filter(|key| !key.is_empty()).map(str::to_owned).ok_or(Fault::SeatFile)
}

fn timed_out(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
}

/// One HTTP/1.1 exchange with 127.0.0.1:<port> within `limit`: the request, then an answer with a
/// status line and Content-Length, read up to that length and no further.
pub fn exchange(port: u16, method: &str, path: &str, body: Option<&str>, limit: Duration) -> Result<Answer, Fault> {
    let deadline = Instant::now() + limit;
    let to = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&to, limit).map_err(|_| Fault::NoConnection(port))?;
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    if let Some(body) = body {
        request.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
    }
    request.push_str("Connection: close\r\n\r\n");
    request.push_str(body.unwrap_or_default());
    let _ = stream.set_write_timeout(Some(limit));
    stream.write_all(request.as_bytes()).map_err(|e| if timed_out(&e) { Fault::Late } else { Fault::CutShort })?;
    let mut got = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut frame: Option<(usize, usize, u16)> = None;
    loop {
        if frame.is_none() {
            if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                frame = Some(head(&got[..end]).map(|(status, length)| (end + 4, end + 4 + length, status))?);
            } else if got.len() > MAX_HEAD {
                return Err(Fault::CutShort);
            }
        }
        if let Some((start, end, status)) = frame {
            if got.len() >= end {
                return Ok(Answer { status, body: String::from_utf8_lossy(&got[start..end]).into_owned() });
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Fault::Late);
        }
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Fault::CutShort),
            Ok(n) => got.extend_from_slice(&chunk[..n]),
            Err(e) if timed_out(&e) || e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err(Fault::CutShort),
        }
    }
}

/// The status code and Content-Length of an answer head; anything else is an answer cut short.
fn head(bytes: &[u8]) -> Result<(u16, usize), Fault> {
    let text = std::str::from_utf8(bytes).map_err(|_| Fault::CutShort)?;
    let mut lines = text.split("\r\n");
    let mut status_line = lines.next().unwrap_or_default().split(' ');
    let (version, code) = (status_line.next().unwrap_or_default(), status_line.next().unwrap_or_default());
    let status = code.parse::<u16>().ok().filter(|s| version.starts_with("HTTP/1.") && code.len() == 3 && (100..=599).contains(s)).ok_or(Fault::CutShort)?;
    let mut lengths = lines.filter_map(|line| line.split_once(':')).filter(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"));
    match (lengths.next(), lengths.next()) {
        (Some((_, value)), None) => value.trim().parse::<usize>().ok().filter(|n| *n <= MAX_BODY).map(|n| (status, n)).ok_or(Fault::CutShort),
        _ => Err(Fault::CutShort),
    }
}

/// Before any key is sent: /agent/health answers 200 with exactly {"status":"ok"} and
/// /agent/capabilities names this data folder as profile_root, 3 s each. Returns the capabilities.
pub fn check_app(port: u16, root: &Path) -> Result<Value, Fault> {
    let get = |path: &str| match exchange(port, "GET", path, None, GET_LIMIT) {
        Ok(answer) if answer.status == 200 => Ok(answer),
        Ok(_) | Err(Fault::Late) => Err(Fault::NotAnswering(port)),
        Err(other) => Err(other),
    };
    if get("/agent/health")?.body != r#"{"status":"ok"}"# {
        return Err(Fault::NotVoxVulgi(port));
    }
    let capabilities = get("/agent/capabilities")?.json();
    match capabilities["profile_root"].as_str() {
        Some(profile_root) if same_root(root, profile_root) => Ok(capabilities),
        _ => Err(Fault::OtherRoot(port)),
    }
}

/// POST /agent/command as the seat: {seat_key, operation_id, command, input}; 10 s, a page read 45 s.
pub fn command(port: u16, key: &str, operation_id: &str, name: &str, input: &Value) -> Result<Answer, Fault> {
    let body = json!({"seat_key": key, "operation_id": operation_id, "command": name, "input": input}).to_string();
    exchange(port, "POST", "/agent/command", Some(&body), if matches!(name, "sourcebook.page.read" | "sourcebook.search.pictures" | "sourcebook.search.videos" | "sourcebook.frames.extract") { READ_PAGE_LIMIT } else { POST_LIMIT })
}
