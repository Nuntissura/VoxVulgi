//! WP-0358: the localhost agent bridge's transport guard and route gates.
//!
//! Transport (called from `lib.rs` `spawn_agent_bridge` and `handle_agent_request`): connection
//! permits, the bounded request head read with its deadline, Host and Origin, OPTIONS, body
//! framing and caps, the CORS echo of the app's own origin, Retry-After and the drain.
//! Route gates (called from `surreal_desktop_bridge.rs` `bridge_route`, never from handlers):
//! the bridge token, `/agent/command` credentials with seat keys, and the freeze route limits.
//! Every refusal is `{"error","code"}` and writes one coalesced `agent_bridge_refused` trace row
//! without the token, a seat key or any request body text (VV-0358-TD-001 to TD-017).

use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::Manager;

pub(crate) const MAX_CONNECTIONS: usize = 16;
pub(crate) const MAX_BODY_BYTES: usize = 16 * 1024;
pub(crate) const COMMAND_MAX_BODY_BYTES: usize = 128 * 1024;
pub(crate) const MAX_HEADER_BYTES: usize = 16 * 1024;
pub(crate) const MAX_HEADER_LINES: usize = 100;
pub(crate) const REQUEST_DEADLINE: Duration = Duration::from_millis(10_000);
pub(crate) const FREEZE_DUMP_MIN_INTERVAL_MS: u64 = 10_000;
/// `worker_alive` and `heartbeat_source_acknowledged` together, in any sliding second.
pub(crate) const FREEZE_EVENT_MAX_PER_SECOND: usize = 2;
/// Every freeze_event name together, in any sliding second (lead decision freeze-event-limit).
pub(crate) const FREEZE_EVENT_MAX_PER_SECOND_ALL_NAMES: usize = 20;
pub(crate) const FREEZE_EVENT_NAMES: &[&str] =
    &["freeze_detected", "freeze_recovered", "worker_alive", "heartbeat_source_acknowledged"];
/// Freeze evidence is never dropped by the 2-a-second window, only by the overall ceiling.
pub(crate) const FREEZE_EVENT_RATE_EXEMPT: &[&str] = &["freeze_detected", "freeze_recovered"];
/// The names the 2-a-second window applies to: every other freeze_event name.
pub(crate) const FREEZE_EVENT_RATE_LIMITED: &[&str] = &["worker_alive", "heartbeat_source_acknowledged"];
const REFUSAL_ROWS_PER_CODE_AND_PATH_PER_SECOND: usize = 1;
const REFUSAL_ROWS_PER_SECOND_TOTAL: usize = 10;
const WINDOW_MS: u64 = 1_000;
const DRAIN_MAX: Duration = Duration::from_millis(1_000);
const DRAIN_MAX_BYTES: usize = 1024 * 1024;
const TRACE_HEADER_VALUE_MAX_CHARS: usize = 128;

/// The app's own origin: `ui_preferences.rs` `ORIGIN`, the origin WP-0357's `vvtile` scheme
/// echoes. Builds with debug assertions also accept the `tauri dev` server (`devUrl`).
const RELEASE_ORIGINS: &[&str] = &["http://tauri.localhost"];
const DEBUG_ORIGINS: &[&str] = &["http://tauri.localhost", "http://localhost:1420"];

pub(crate) fn allowed_origins_for(debug_assertions: bool) -> &'static [&'static str] {
    if debug_assertions { DEBUG_ORIGINS } else { RELEASE_ORIGINS }
}

pub(crate) fn allowed_origins() -> &'static [&'static str] {
    allowed_origins_for(cfg!(debug_assertions))
}

/// Every path `surreal_desktop_bridge.rs` `BRIDGE_ENDPOINTS` serves (a test there keeps the two
/// equal). Trace rows name one of these or "other", never a client-chosen string.
pub(crate) const BRIDGE_PATHS: &[&str] = &[
    "/agent/health", "/agent/state", "/agent/capabilities", "/agent/manual", "/agent/jobs_tracks",
    "/agent/subscriptions_activity", "/agent/provider_verify", "/agent/navigate", "/agent/snapshot",
    "/agent/dump", "/agent/ui_audit", "/agent/ui_action", "/agent/command",
    "/agent/subscription_status", "/agent/freeze_event", "/agent/freeze_dump",
    "/agent/localization_offline_proof",
];

pub(crate) fn path_label(path: &str) -> &'static str {
    BRIDGE_PATHS.iter().copied().find(|served| *served == path).unwrap_or("other")
}

fn method_label(method: &str) -> &'static str {
    ["GET", "POST", "OPTIONS", "HEAD", "PUT", "DELETE", "PATCH"]
        .into_iter()
        .find(|known| *known == method)
        .unwrap_or("other")
}

pub(crate) fn body_cap(path: &str) -> usize {
    if path == "/agent/command" { COMMAND_MAX_BODY_BYTES } else { MAX_BODY_BYTES }
}

/// `/agent/capabilities` `bridge_limits`: the contract's `interface.limits` plus the origins
/// this build accepts.
pub(crate) fn bridge_limits() -> Value {
    json!({
        "max_connections": MAX_CONNECTIONS,
        "max_body_bytes": MAX_BODY_BYTES,
        "command_max_body_bytes": COMMAND_MAX_BODY_BYTES,
        "max_header_bytes": MAX_HEADER_BYTES,
        "max_header_lines": MAX_HEADER_LINES,
        "request_deadline_ms": REQUEST_DEADLINE.as_millis() as u64,
        "freeze_dump_min_interval_ms": FREEZE_DUMP_MIN_INTERVAL_MS,
        "freeze_event_max_per_second": FREEZE_EVENT_MAX_PER_SECOND,
        "freeze_event_rate_limited_names": FREEZE_EVENT_RATE_LIMITED,
        "freeze_event_exempt_names": FREEZE_EVENT_RATE_EXEMPT,
        "freeze_event_overall_max_per_second": FREEZE_EVENT_MAX_PER_SECOND_ALL_NAMES,
        "freeze_event_names": FREEZE_EVENT_NAMES,
        "refusal_rows_per_code_and_path_per_second": REFUSAL_ROWS_PER_CODE_AND_PATH_PER_SECOND,
        "refusal_rows_per_second_total": REFUSAL_ROWS_PER_SECOND_TOTAL,
        "allowed_origins": allowed_origins(),
        "seat_calls_per_second": SEAT_CALLS_PER_SECOND,
        "seat_calls_per_minute": SEAT_CALLS_PER_MINUTE,
        "max_seats": MAX_SEATS,
        "max_enabled_seats": MAX_ENABLED_SEATS,
        "seat_lookup_max_rows": SEAT_LOOKUP_MAX_ROWS,
    })
}

// ---------------------------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) code: &'static str,
    pub(crate) status: &'static str,
    pub(crate) error: String,
    pub(crate) retry_after_ms: Option<u64>,
    origin: Option<String>,
    host: Option<String>,
    content_length: Option<u64>,
    in_flight: Option<usize>,
    /// `too_many` only (WP-0366): the violated seat limit and its wall-clock reset.
    limit: Option<&'static str>,
    reset_at_ms: Option<i64>,
}

impl Refusal {
    fn new(code: &'static str, status: &'static str, error: impl Into<String>) -> Self {
        Self {
            code, status, error: error.into(),
            retry_after_ms: None, origin: None, host: None, content_length: None, in_flight: None,
            limit: None, reset_at_ms: None,
        }
    }

    /// WP-0366: a seat over its call limit. The fixed sentence names the limit, never the seat.
    pub(crate) fn too_many(limit: &'static str, retry_after_ms: u64, reset_at_ms: i64) -> Self {
        let error = if limit == LIMIT_PER_MINUTE {
            "This seat may make 60 calls a minute; wait retry_after_ms milliseconds, until reset_at_ms, then call again."
        } else {
            "This seat may make 2 calls a second; wait retry_after_ms milliseconds, until reset_at_ms, then call again."
        };
        let mut refusal = Self::new("too_many", "429 Too Many Requests", error);
        refusal.retry_after_ms = Some(retry_after_ms.max(1));
        refusal.limit = Some(limit);
        refusal.reset_at_ms = Some(reset_at_ms);
        refusal
    }

    pub(crate) fn token_required() -> Self {
        Self::new("token_required", "403 Forbidden",
            "Send the bridge token from agent_bridge.json as \"bridge_token\" in the JSON body.")
    }

    pub(crate) fn seat_refused() -> Self {
        Self::new("seat_refused", "403 Forbidden",
            "This seat key is not accepted; send the seat key from your seat file or the bridge token.")
    }

    pub(crate) fn not_permitted() -> Self {
        Self::new("not_permitted", "403 Forbidden",
            "This seat may not run this command; GET /agent/capabilities lists seat_commands.")
    }

    pub(crate) fn actor_mismatch() -> Self {
        Self::new("actor_mismatch", "403 Forbidden",
            "A seat acts as its own name; send actor_id equal to the seat name or leave it out.")
    }

    fn host_missing(value: Option<&str>) -> Self {
        let mut refusal = Self::new("host_refused", "400 Bad Request",
            "Send exactly one Host header: 127.0.0.1:<port> or localhost:<port>.");
        refusal.host = value.map(trace_header_value);
        refusal
    }

    fn host_other(value: &str) -> Self {
        let mut refusal = Self::new("host_refused", "421 Misdirected Request",
            "The bridge answers only Host 127.0.0.1:<port> or localhost:<port>.");
        refusal.host = Some(trace_header_value(value));
        refusal
    }

    fn origin_refused(value: &str) -> Self {
        let mut refusal = Self::new("origin_refused", "403 Forbidden",
            "The bridge answers only requests without Origin or from the VoxVulgi app itself.");
        refusal.origin = Some(trace_header_value(value));
        refusal
    }

    fn body_too_large(content_length: Option<u64>, cap: usize) -> Self {
        let mut refusal = Self::new("body_too_large", "413 Payload Too Large",
            format!("The request body is larger than {cap} bytes allowed on this route; send a smaller body."));
        refusal.content_length = content_length;
        refusal
    }

    fn headers_too_large() -> Self {
        Self::new("headers_too_large", "431 Request Header Fields Too Large",
            "The request line and headers exceed 16384 bytes or 100 header lines; send fewer or shorter headers.")
    }

    fn length_required() -> Self {
        Self::new("length_required", "411 Length Required",
            "Transfer-Encoding is not accepted; send the body with a Content-Length header.")
    }

    pub(crate) fn bad_request(error: impl Into<String>) -> Self {
        Self::new("bad_request", "400 Bad Request", error)
    }

    fn request_timeout() -> Self {
        Self::new("request_timeout", "408 Request Timeout",
            "Send the whole request within 10 seconds of connecting.")
    }

    pub(crate) fn rate_limited(retry_after_ms: u64) -> Self {
        let mut refusal = Self::new("rate_limited", "429 Too Many Requests",
            "Too many requests to this route; retry after retry_after_ms milliseconds.");
        refusal.retry_after_ms = Some(retry_after_ms.max(1));
        refusal
    }

    fn too_many_connections(in_flight: usize) -> Self {
        let mut refusal = Self::new("too_many_connections", "503 Service Unavailable",
            "The bridge already has 16 connections open; retry after retry_after_ms milliseconds.");
        refusal.retry_after_ms = Some(1_000);
        refusal.in_flight = Some(in_flight);
        refusal
    }

    /// Today's text for an unknown freeze event, now with its code.
    pub(crate) fn unknown_event() -> Self {
        Self::new("unknown_event", "400 Bad Request", "unsupported freeze/heartbeat event")
    }

    pub(crate) fn status_number(&self) -> u16 {
        status_number(self.status)
    }

    pub(crate) fn body(&self) -> String {
        let mut body = json!({"error": self.error, "code": self.code});
        if let Some(retry_after_ms) = self.retry_after_ms {
            body["retry_after_ms"] = json!(retry_after_ms);
        }
        if let (Some(limit), Some(reset_at_ms)) = (self.limit, self.reset_at_ms) {
            body["limit"] = json!(limit);
            body["reset_at_ms"] = json!(reset_at_ms);
        }
        body.to_string()
    }

    pub(crate) fn response(&self) -> (&'static str, String) {
        (self.status, self.body())
    }

    /// `agent_bridge_refused` details: header values only for their own refusal, never a body.
    /// The served route is named `route`, not `path`: the trace writer redacts every key that
    /// contains "path" (WP-0358 defect D1, VV-0358-TD-022).
    fn row_details(&self, method: &str, path: &str, suppressed: u64) -> Value {
        let mut details = json!({
            "code": self.code,
            "status": self.status_number(),
            "method": method_label(method),
            "route": path_label(path),
            "suppressed": suppressed,
        });
        if self.code == "origin_refused" {
            details["origin"] = json!(self.origin);
        }
        if self.code == "host_refused" {
            details["host"] = json!(self.host);
        }
        if self.code == "body_too_large" {
            details["content_length"] = json!(self.content_length);
        }
        if self.code == "too_many_connections" {
            details["in_flight"] = json!(self.in_flight);
        }
        if self.code == "rate_limited" {
            details["retry_after_ms"] = json!(self.retry_after_ms);
        }
        if self.code == "too_many" {
            details["retry_after_ms"] = json!(self.retry_after_ms);
            details["limit"] = json!(self.limit);
        }
        details
    }
}

fn trace_header_value(value: &str) -> String {
    value.chars().take(TRACE_HEADER_VALUE_MAX_CHARS).collect()
}

fn status_number(status: &str) -> u16 {
    status.split(' ').next().and_then(|code| code.parse().ok()).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Refusal rows: at most one per (code, path) and ten overall per second, with a suppressed count
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
pub(crate) struct RefusalCoalescer {
    last_row_ms: HashMap<(&'static str, &'static str), u64>,
    suppressed: HashMap<(&'static str, &'static str), u64>,
    recent_rows: VecDeque<u64>,
}

impl RefusalCoalescer {
    /// `Some(suppressed)` when a row may be written now, with the refusals of this code and path
    /// not written since its last row; `None` when this refusal is only counted.
    pub(crate) fn admit(&mut self, now_ms: u64, code: &'static str, path: &'static str) -> Option<u64> {
        while self.recent_rows.front().is_some_and(|&at| now_ms.saturating_sub(at) >= WINDOW_MS) {
            self.recent_rows.pop_front();
        }
        let key = (code, path);
        let key_free = self.last_row_ms.get(&key).is_none_or(|&at| now_ms.saturating_sub(at) >= WINDOW_MS);
        if key_free && self.recent_rows.len() < REFUSAL_ROWS_PER_SECOND_TOTAL {
            self.last_row_ms.insert(key, now_ms);
            self.recent_rows.push_back(now_ms);
            return Some(self.suppressed.remove(&key).unwrap_or(0));
        }
        *self.suppressed.entry(key).or_insert(0) += 1;
        None
    }
}

/// Coalesces one refusal and hands the row details to `sink` when a row is due.
pub(crate) fn record_refusal_with(
    coalescer: &mut RefusalCoalescer, now_ms: u64, refusal: &Refusal, method: &str, path: &str,
    sink: impl FnOnce(Value),
) {
    if let Some(suppressed) = coalescer.admit(now_ms, refusal.code, path_label(path)) {
        sink(refusal.row_details(method, path, suppressed));
    }
}

fn monotonic_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn refusal_coalescer() -> &'static Mutex<RefusalCoalescer> {
    static COALESCER: OnceLock<Mutex<RefusalCoalescer>> = OnceLock::new();
    COALESCER.get_or_init(|| Mutex::new(RefusalCoalescer::default()))
}

/// Writes through the app's diagnostics trace; dropped silently before the app state exists.
fn write_refusal_row(details: Value) {
    let Some(app) = crate::AGENT_APP_HANDLE.get() else { return };
    let Some(state) = app.try_state::<crate::AppState>() else { return };
    let _ = crate::append_diagnostics_trace_row_best_effort(&state.paths, "agent_bridge_refused", details, "warn");
}

pub(crate) fn record_refusal(refusal: &Refusal, method: &str, path: &str) {
    let mut details = None;
    {
        let mut coalescer = refusal_coalescer().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        record_refusal_with(&mut coalescer, monotonic_ms(), refusal, method, path, |row| details = Some(row));
    }
    if let Some(details) = details {
        write_refusal_row(details);
    }
}

/// Records a route refusal and returns its response (used by `bridge_route`).
pub(crate) fn refuse(refusal: Refusal, method: &str, path: &str) -> (&'static str, String) {
    record_refusal(&refusal, method, path);
    refusal.response()
}

// ---------------------------------------------------------------------------------------------
// Connections
// ---------------------------------------------------------------------------------------------

pub(crate) struct ConnectionPermits {
    in_flight: Arc<AtomicUsize>,
    max: usize,
}

impl ConnectionPermits {
    pub(crate) fn new(max: usize) -> Self {
        Self { in_flight: Arc::new(AtomicUsize::new(0)), max }
    }

    pub(crate) fn try_acquire(&self) -> Option<ConnectionPermit> {
        let mut current = self.in_flight.load(Ordering::SeqCst);
        loop {
            if current >= self.max {
                return None;
            }
            match self.in_flight.compare_exchange_weak(current, current + 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => {
                    return Some(ConnectionPermit {
                        in_flight: Arc::clone(&self.in_flight),
                        accepted_at: Instant::now(),
                    })
                }
                Err(actual) => current = actual,
            }
        }
    }

    pub(crate) fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }
}

/// Held by one connection thread; released on every exit path, panics included.
pub(crate) struct ConnectionPermit {
    in_flight: Arc<AtomicUsize>,
    accepted_at: Instant,
}

impl ConnectionPermit {
    pub(crate) fn deadline(&self) -> Instant {
        self.accepted_at + REQUEST_DEADLINE
    }
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The 17th connection: a fixed 503 written from the accept thread, only already-buffered bytes
/// read (non-blocking, never waiting), then closed.
pub(crate) fn refuse_connection(stream: &mut TcpStream, in_flight: usize) {
    let refusal = Refusal::too_many_connections(in_flight);
    let _ = stream.set_nonblocking(true);
    let _ = stream.write_all(reply_text(&refusal, None).as_bytes());
    let _ = stream.shutdown(Shutdown::Write);
    let mut scratch = [0u8; 4096];
    let mut drained = 0;
    while drained < 64 * 1024 {
        match stream.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(read) => drained += read,
        }
    }
    record_refusal(&refusal, "unknown", "");
}

/// After a refusal sent before the body was read: shut the write side and drain at most 1 s and
/// 1 MiB, so the client reads the status instead of a connection reset.
pub(crate) fn shutdown_and_drain(stream: &mut TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let started = Instant::now();
    let mut scratch = [0u8; 8192];
    let mut drained = 0;
    while drained < DRAIN_MAX_BYTES {
        let elapsed = started.elapsed();
        if elapsed >= DRAIN_MAX {
            break;
        }
        let _ = stream.set_read_timeout(Some((DRAIN_MAX - elapsed).max(Duration::from_millis(1))));
        match stream.read(&mut scratch) {
            Ok(0) | Err(_) => break,
            Ok(read) => drained += read,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Request head and body
// ---------------------------------------------------------------------------------------------

/// A request source whose next blocking read can be bounded to the time left before the deadline.
pub(crate) trait BridgeInput: Read {
    fn bound_next_read(&mut self, remaining: Duration);
}

impl BridgeInput for TcpStream {
    fn bound_next_read(&mut self, remaining: Duration) {
        let _ = self.set_read_timeout(Some(remaining.max(Duration::from_millis(1))));
    }
}

#[derive(Debug)]
pub(crate) struct RequestHead {
    pub(crate) method: String,
    pub(crate) target: String,
    /// Names lowercased, values trimmed, in arrival order.
    headers: Vec<(String, String)>,
}

impl RequestHead {
    fn values(&self, name: &str) -> Vec<&str> {
        self.headers.iter().filter(|(header, _)| header == name).map(|(_, value)| value.as_str()).collect()
    }
}

pub(crate) enum HeadRead {
    Head { head: RequestHead, rest: Vec<u8> },
    Refused(Refusal),
    Closed,
}

/// Index just past the head's last line and the separator length (`\r\n` or `\n`).
fn head_end(buffer: &[u8]) -> Option<(usize, usize)> {
    for index in 0..buffer.len() {
        if buffer[index] != b'\n' {
            continue;
        }
        if buffer.get(index + 1) == Some(&b'\n') {
            return Some((index + 1, 1));
        }
        if buffer.get(index + 1) == Some(&b'\r') && buffer.get(index + 2) == Some(&b'\n') {
            return Some((index + 1, 2));
        }
    }
    None
}

fn timed_out(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

/// Reads the request line and headers: at most 16,384 bytes and 100 header lines, before
/// `deadline`. Bytes read past the head are returned as the start of the body.
pub(crate) fn read_head<R: BridgeInput>(input: &mut R, deadline: Instant) -> HeadRead {
    let mut buffer: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        if let Some((end, separator)) = head_end(&buffer) {
            if end > MAX_HEADER_BYTES {
                return HeadRead::Refused(Refusal::headers_too_large());
            }
            let rest = buffer[end + separator..].to_vec();
            return match parse_head(&buffer[..end]) {
                Ok(head) => HeadRead::Head { head, rest },
                Err(refusal) => HeadRead::Refused(refusal),
            };
        }
        let lines = buffer.iter().filter(|&&byte| byte == b'\n').count();
        if buffer.len() > MAX_HEADER_BYTES + 2 || lines > MAX_HEADER_LINES + 1 {
            return HeadRead::Refused(Refusal::headers_too_large());
        }
        let now = Instant::now();
        if now >= deadline {
            return HeadRead::Refused(Refusal::request_timeout());
        }
        input.bound_next_read(deadline - now);
        match input.read(&mut chunk) {
            Ok(0) if buffer.is_empty() => return HeadRead::Closed,
            Ok(0) => return HeadRead::Refused(Refusal::bad_request(
                "The connection closed before the request headers ended; send the whole request.")),
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(error) if timed_out(&error) => continue,
            Err(_) => return HeadRead::Closed,
        }
    }
}

fn parse_head(raw: &[u8]) -> Result<RequestHead, Refusal> {
    let header_error = || Refusal::bad_request("Send each header as Name: value on its own line.");
    let text = std::str::from_utf8(raw).map_err(|_| header_error())?;
    let mut lines = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line));
    let request_line = lines.next().unwrap_or_default();
    let parts: Vec<&str> = request_line.split(' ').collect();
    let valid_line = parts.len() == 3
        && !parts[0].is_empty()
        && parts[0].len() <= 16
        && parts[0].bytes().all(|byte| byte.is_ascii_uppercase())
        && !parts[1].is_empty()
        && parts[2].starts_with("HTTP/1.");
    if !valid_line {
        return Err(Refusal::bad_request("Send a request line of the form METHOD /path HTTP/1.1."));
    }
    let mut headers = Vec::new();
    for line in lines.filter(|line| !line.is_empty()) {
        if line.starts_with([' ', '\t']) {
            return Err(header_error());
        }
        let (name, value) = line.split_once(':').ok_or_else(header_error)?;
        if name.is_empty() || name.bytes().any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control()) {
            return Err(header_error());
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    if headers.len() > MAX_HEADER_LINES {
        return Err(Refusal::headers_too_large());
    }
    Ok(RequestHead { method: parts[0].to_string(), target: parts[1].to_string(), headers })
}

/// Exactly one Host equal (ASCII case-insensitive) to the loopback name and the accepted port.
pub(crate) fn check_host(head: &RequestHead, local_port: u16) -> Result<(), Refusal> {
    let hosts = head.values("host");
    let [host] = hosts.as_slice() else {
        return Err(Refusal::host_missing(hosts.first().copied()));
    };
    let allowed = [format!("127.0.0.1:{local_port}"), format!("localhost:{local_port}")];
    if allowed.iter().any(|allowed| allowed.eq_ignore_ascii_case(host)) {
        Ok(())
    } else {
        Err(Refusal::host_other(host))
    }
}

/// Origin absent, or exactly one Origin equal (exact, case-sensitive) to an allowed origin.
pub(crate) fn check_origin(head: &RequestHead, allowed: &[&'static str]) -> Result<Option<&'static str>, Refusal> {
    let origins = head.values("origin");
    match origins.as_slice() {
        [] => Ok(None),
        [origin] => allowed.iter().copied().find(|allowed| allowed == origin)
            .map(Some)
            .ok_or_else(|| Refusal::origin_refused(origin)),
        [first, ..] => Err(Refusal::origin_refused(first)),
    }
}

/// The body length, decided from the headers alone before any body byte is read.
pub(crate) fn body_length(head: &RequestHead, path: &str) -> Result<usize, Refusal> {
    if !head.values("transfer-encoding").is_empty() {
        return Err(Refusal::length_required());
    }
    let lengths = head.values("content-length");
    let raw = match lengths.as_slice() {
        [] => return Ok(0),
        [raw] => *raw,
        _ => return Err(Refusal::bad_request(
            "Send exactly one Content-Length header with the body length in bytes.")),
    };
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Refusal::bad_request("Send exactly one Content-Length header with the body length in bytes."));
    }
    let cap = body_cap(path);
    match raw.parse::<u64>() {
        Ok(length) if length <= cap as u64 => Ok(length as usize),
        Ok(length) => Err(Refusal::body_too_large(Some(length), cap)),
        Err(_) => Err(Refusal::body_too_large(None, cap)),
    }
}

pub(crate) enum BodyRead {
    Body(Vec<u8>),
    Refused(Refusal),
    Closed,
}

/// Reads exactly `length` bytes (already capped) before `deadline`, starting with `rest`.
pub(crate) fn read_body<R: BridgeInput>(input: &mut R, rest: Vec<u8>, length: usize, deadline: Instant) -> BodyRead {
    let mut body = rest;
    body.truncate(length);
    body.reserve_exact(length - body.len());
    let mut chunk = [0u8; 8192];
    while body.len() < length {
        let now = Instant::now();
        if now >= deadline {
            return BodyRead::Refused(Refusal::request_timeout());
        }
        input.bound_next_read(deadline - now);
        let want = (length - body.len()).min(chunk.len());
        match input.read(&mut chunk[..want]) {
            Ok(0) => return BodyRead::Refused(Refusal::bad_request(
                "The body ended before Content-Length bytes arrived; send the whole body.")),
            Ok(read) => body.extend_from_slice(&chunk[..read]),
            Err(error) if timed_out(&error) => continue,
            Err(_) => return BodyRead::Closed,
        }
    }
    BodyRead::Body(body)
}

// ---------------------------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------------------------

/// CORS headers for a request from an allowed origin only; never a wildcard.
pub(crate) fn cors_headers(origin: Option<&str>) -> String {
    origin.map(|origin| format!(
        "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Max-Age: 86400\r\n"
    )).unwrap_or_default()
}

/// `Retry-After` seconds for 429 and 503 answers whose body carries `retry_after_ms`.
pub(crate) fn retry_after_seconds(status: &str, body: &str) -> Option<u64> {
    if !matches!(status_number(status), 429 | 503) {
        return None;
    }
    let milliseconds = serde_json::from_str::<Value>(body).ok()?.get("retry_after_ms")?.as_u64()?;
    Some(milliseconds.div_ceil(1_000).max(1))
}

pub(crate) fn http_response(status: &str, body: &str, cors_origin: Option<&str>) -> String {
    let retry_after = retry_after_seconds(status, body)
        .map(|seconds| format!("Retry-After: {seconds}\r\n"))
        .unwrap_or_default();
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}{retry_after}Connection: close\r\n\r\n{body}",
        body.len(),
        cors_headers(cors_origin),
    )
}

fn reply_text(refusal: &Refusal, cors_origin: Option<&str>) -> String {
    http_response(refusal.status, &refusal.body(), cors_origin)
}

pub(crate) struct Reply {
    pub(crate) text: String,
    /// The request body was not (fully) read: shut the write side and drain before closing.
    pub(crate) drain: bool,
}

fn refused_reply(refusal: Refusal, method: &str, path: &str, cors_origin: Option<&str>) -> Reply {
    record_refusal(&refusal, method, path);
    Reply { text: reply_text(&refusal, cors_origin), drain: true }
}

/// Steps 2 to 9 of the request order (VV-0358-TD-002) for one connection. `None`: the client
/// closed or the socket failed before a request could be answered.
pub(crate) fn answer<R: BridgeInput>(
    input: &mut R,
    local_port: u16,
    deadline: Instant,
    route: impl FnOnce(&str, &str, &str) -> (&'static str, String),
) -> Option<Reply> {
    let (head, rest) = match read_head(input, deadline) {
        HeadRead::Closed => return None,
        HeadRead::Refused(refusal) => return Some(refused_reply(refusal, "unknown", "", None)),
        HeadRead::Head { head, rest } => (head, rest),
    };
    let (method, path) = (head.method.as_str(), head.target.as_str());
    let allowed = allowed_origins();
    let cors = check_origin(&head, allowed).ok().flatten();
    if let Err(refusal) = check_host(&head, local_port) {
        return Some(refused_reply(refusal, method, path, cors));
    }
    if let Err(refusal) = check_origin(&head, allowed) {
        return Some(refused_reply(refusal, method, path, None));
    }
    if method == "OPTIONS" {
        return Some(Reply { text: http_response("204 No Content", "", cors), drain: true });
    }
    let length = match body_length(&head, path) {
        Ok(length) => length,
        Err(refusal) => return Some(refused_reply(refusal, method, path, cors)),
    };
    let body = match read_body(input, rest, length, deadline) {
        BodyRead::Body(body) => body,
        BodyRead::Refused(refusal) => return Some(refused_reply(refusal, method, path, cors)),
        BodyRead::Closed => return None,
    };
    let (status, response_body) = route(method, path, &String::from_utf8_lossy(&body));
    Some(Reply { text: http_response(status, &response_body, cors), drain: false })
}

// ---------------------------------------------------------------------------------------------
// Route gates
// ---------------------------------------------------------------------------------------------

/// Constant-time comparison against the process token; an unset or empty token matches nothing.
pub(crate) fn token_matches(expected: Option<&str>, supplied: &str) -> bool {
    expected
        .filter(|expected| !expected.is_empty())
        .is_some_and(|expected| crate::constant_time_token_eq(expected.as_bytes(), supplied.as_bytes()))
}

/// Token routes other than `/agent/command`: a JSON object with the right `bridge_token`. A
/// `seat_key` is ignored here, so such a request answers `token_required`.
pub(crate) fn token_gate(body: &str, expected: Option<&str>) -> Result<(), Refusal> {
    let parsed = serde_json::from_str::<Value>(body).ok().filter(Value::is_object)
        .ok_or_else(|| Refusal::bad_request("Send a JSON object body that includes \"bridge_token\"."))?;
    let supplied = parsed.get("bridge_token").and_then(Value::as_str).unwrap_or_default();
    if token_matches(expected, supplied) { Ok(()) } else { Err(Refusal::token_required()) }
}

pub(crate) const SEAT_KEY_PREFIX: &str = "vvseat1";
/// Commands a seat key may run (WP-0366): exact names, in code only, never read from a file.
/// WP-0373 (VV-0373-TD-005): the toolbox's two lists and `sourcebook.source.add`, a write that
/// follows `actions_enabled` like every write and carries the verified seat as actor; MT-03 adds
/// `sourcebook.page.read` (a write: VoxVulgi sends the request). `sourcebook.fetch.pause` is the
/// operator's and is not listed.
pub(crate) const SEAT_ALLOWED_COMMANDS: &[&str] = &["sourcebook.status", "sourcebook.lookup", "sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.pictures.review", "sourcebook.run.status", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.calendar.resolve", "sourcebook.site.finding", "sourcebook.frames.list", "sourcebook.frames.evidence.list", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.resume", "sourcebook.job.file", "sourcebook.task.list", "sourcebook.task.save"];
/// WP-0366 seat caps and call limits (`/agent/capabilities` `bridge_limits`).
pub(crate) const MAX_SEATS: usize = 4;
pub(crate) const MAX_ENABLED_SEATS: usize = 3;
pub(crate) const SEAT_LOOKUP_MAX_ROWS: usize = 100;
pub(crate) const SEAT_CALLS_PER_SECOND: usize = 2;
pub(crate) const SEAT_CALLS_PER_MINUTE: usize = 60;
pub(crate) const SECOND_WINDOW_MS: u64 = 1_000;
pub(crate) const MINUTE_WINDOW_MS: u64 = 60_000;
pub(crate) const LIMIT_PER_SECOND: &str = "2_per_second";
pub(crate) const LIMIT_PER_MINUTE: &str = "60_per_minute";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SeatKey<'a> {
    pub(crate) seat: &'a str,
    #[allow(dead_code)] // the verifier hashes the whole key; the parts are checked for shape
    pub(crate) secret: &'a str,
}

/// `vvseat1.<seat>.<secret>`: seat `^[a-z][a-z0-9-]{1,30}$`, secret `^[0-9a-f]{64}$`.
pub(crate) fn parse_seat_key(key: &str) -> Option<SeatKey<'_>> {
    let mut parts = key.splitn(3, '.');
    let (prefix, seat, secret) = (parts.next()?, parts.next()?, parts.next()?);
    let seat_ok = (2..=31).contains(&seat.len())
        && seat.as_bytes()[0].is_ascii_lowercase()
        && seat.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    let secret_ok = secret.len() == 64 && secret.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    (prefix == SEAT_KEY_PREFIX && seat_ok && secret_ok).then_some(SeatKey { seat, secret })
}

/// Lowercase hex SHA-256 of the whole key string: all VoxVulgi keeps of a seat key.
pub(crate) fn seat_key_sha256(key: &str) -> String {
    format!("{:x}", Sha256::digest(key.as_bytes()))
}

/// VoxVulgi's record of one seat (WP-0366 `config/agent_seats.json`); never holds the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SeatRecord {
    pub(crate) seat: String,
    pub(crate) key_sha256: String,
    pub(crate) enabled: bool,
    pub(crate) created_at_ms: i64,
}

/// The seats the bridge verifies against. WP-0366 keeps the live copy in `agent_seats::SEATS`;
/// the bridge clones it (at most 4 records) for each request.
#[derive(Debug, Clone, Default)]
pub(crate) struct SeatRegistry {
    seats: Vec<SeatRecord>,
}

impl SeatRegistry {
    pub(crate) const fn empty() -> Self {
        Self { seats: Vec::new() }
    }

    #[cfg(test)]
    pub(crate) fn with_seats(seats: Vec<SeatRecord>) -> Self {
        Self { seats }
    }

    pub(crate) fn from_records(seats: Vec<SeatRecord>) -> Self {
        Self { seats }
    }

    pub(crate) fn records(&self) -> &[SeatRecord] {
        &self.seats
    }

    pub(crate) fn find(&self, seat: &str) -> Option<&SeatRecord> {
        self.seats.iter().find(|record| record.seat == seat)
    }
}

/// Calls left after an admitted seat call, counted with that call (WP-0366 `calls_left`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Admitted {
    pub(crate) seat: String,
    pub(crate) this_second: usize,
    pub(crate) this_minute: usize,
}

type MonoClock = Box<dyn Fn() -> u64 + Send + Sync>;
type WallClock = Box<dyn Fn() -> i64 + Send + Sync>;

#[derive(Default)]
struct SeatLog {
    /// Admitted call times per seat name, monotonic ms, oldest first, at most 60 kept.
    logs: HashMap<String, VecDeque<u64>>,
    last_call_wall_ms: HashMap<String, i64>,
}

/// WP-0366 per-seat call limit: an exact sliding log, 2 in any 1,000 ms and 60 in any 60,000 ms,
/// no burst. Keyed by seat name, so New key, Disable and Enable keep the log; a restart clears it.
pub(crate) struct SeatLimiter {
    inner: Mutex<SeatLog>,
    mono: MonoClock,
    wall: WallClock,
}

impl SeatLimiter {
    pub(crate) fn new() -> Self {
        let start = Instant::now();
        Self::with_clocks(Box::new(move || start.elapsed().as_millis() as u64), Box::new(crate::now_epoch_ms_i64))
    }

    pub(crate) fn with_clocks(mono: MonoClock, wall: WallClock) -> Self {
        Self { inner: Mutex::new(SeatLog::default()), mono, wall }
    }

    /// Admits one call of a verified seat or refuses it `too_many`; a refused call changes nothing.
    /// A poisoned log refuses every seat (fail closed).
    pub(crate) fn admit(&self, seat: &str) -> Result<Admitted, Refusal> {
        let t = (self.mono)();
        let mut log = self.inner.lock().map_err(|_| Refusal::seat_refused())?;
        let entries = log.logs.get(seat);
        let recent = |entries: &VecDeque<u64>| entries.iter().copied().filter(|&x| x + MINUTE_WINDOW_MS > t).collect::<VecDeque<u64>>();
        let window = entries.map(recent).unwrap_or_default();
        let c1 = window.iter().filter(|&&x| x + SECOND_WINDOW_MS > t).count();
        let c60 = window.len();
        if c1 < SEAT_CALLS_PER_SECOND && c60 < SEAT_CALLS_PER_MINUTE {
            let mut window = window;
            window.push_back(t);
            log.logs.insert(seat.to_string(), window);
            log.last_call_wall_ms.insert(seat.to_string(), (self.wall)());
            return Ok(Admitted {
                seat: seat.to_string(),
                this_second: SEAT_CALLS_PER_SECOND - (c1 + 1),
                this_minute: SEAT_CALLS_PER_MINUTE - (c60 + 1),
            });
        }
        let r1 = (c1 >= SEAT_CALLS_PER_SECOND)
            .then(|| window.iter().copied().find(|&x| x + SECOND_WINDOW_MS > t).map(|x| x + SECOND_WINDOW_MS))
            .flatten();
        let r60 = (c60 >= SEAT_CALLS_PER_MINUTE).then(|| window.front().map(|&x| x + MINUTE_WINDOW_MS)).flatten();
        let (reset, limit) = match (r1, r60) {
            (Some(second), Some(minute)) if second > minute => (second, LIMIT_PER_SECOND),
            (_, Some(minute)) => (minute, LIMIT_PER_MINUTE),
            (Some(second), None) => (second, LIMIT_PER_SECOND),
            (None, None) => return Err(Refusal::seat_refused()),
        };
        let retry_after_ms = reset.saturating_sub(t).max(1);
        Err(Refusal::too_many(limit, retry_after_ms, (self.wall)() + retry_after_ms as i64))
    }

    /// Admitted calls of `seat` in the last 60,000 ms (the Options row).
    pub(crate) fn calls_last_minute(&self, seat: &str) -> usize {
        let now = (self.mono)();
        self.inner.lock().ok()
            .and_then(|log| log.logs.get(seat).map(|entries| entries.iter().filter(|&&x| x + MINUTE_WINDOW_MS > now).count()))
            .unwrap_or(0)
    }

    pub(crate) fn last_call_wall_ms(&self, seat: &str) -> Option<i64> {
        self.inner.lock().ok().and_then(|log| log.last_call_wall_ms.get(seat).copied())
    }
}

/// Verifier then actor rule: the seat name the request acts as.
pub(crate) fn verify_seat(registry: &SeatRegistry, key: &str, actor_id: Option<&Value>) -> Result<String, Refusal> {
    let parsed = parse_seat_key(key).ok_or_else(Refusal::seat_refused)?;
    let record = registry.find(parsed.seat).ok_or_else(Refusal::seat_refused)?;
    let digest = seat_key_sha256(key);
    if !crate::constant_time_token_eq(record.key_sha256.as_bytes(), digest.as_bytes()) || !record.enabled {
        return Err(Refusal::seat_refused());
    }
    match actor_id {
        None | Some(Value::Null) => {}
        Some(Value::String(actor)) if actor == parsed.seat => {}
        Some(_) => return Err(Refusal::actor_mismatch()),
    }
    Ok(parsed.seat.to_string())
}

pub(crate) fn seat_may_run(command: &str, allowed: &[&str]) -> Result<(), Refusal> {
    if allowed.contains(&command) { Ok(()) } else { Err(Refusal::not_permitted()) }
}

/// `/agent/command` credentials: the full token (constant time; actor self-declared, unverified)
/// or a seat key (actor is the seat name, verified). Both present is `bad_request`. A seat is
/// verified (`seat_refused`, `actor_mismatch`), then counted by the limiter (`too_many`), then
/// checked against the allow-list (`not_permitted`); `seat_key` is taken out of the request before
/// any of that, so no handler, receipt or row ever sees it; `actor_id` becomes the seat name and
/// `admitted` holds the calls left. Returns `actor_verified`.
pub(crate) fn command_credentials(
    request: &mut Value, expected_token: Option<&str>, registry: &SeatRegistry, limiter: &SeatLimiter,
    allowed: &[&str], admitted: &mut Option<Admitted>,
) -> Result<bool, Refusal> {
    let Some(object) = request.as_object_mut() else {
        return Err(Refusal::bad_request(
            "Invalid command request; send a JSON object with bridge_token or seat_key, actor_id, operation_id, command and input."));
    };
    let present = |name: &str| object.get(name).is_some_and(|value| !value.is_null());
    let (has_token, has_seat) = (present("bridge_token"), present("seat_key"));
    if has_token && has_seat {
        return Err(Refusal::bad_request("Send either bridge_token or seat_key, not both."));
    }
    if has_seat {
        let key = object.remove("seat_key");
        let key = key.as_ref().and_then(Value::as_str).ok_or_else(Refusal::seat_refused)?;
        let seat = verify_seat(registry, key, object.get("actor_id"))?;
        let counted = limiter.admit(&seat)?;
        seat_may_run(object.get("command").and_then(Value::as_str).unwrap_or_default(), allowed)?;
        object.insert("actor_id".to_string(), Value::String(seat));
        *admitted = Some(counted);
        return Ok(true);
    }
    let supplied = object.get("bridge_token").and_then(Value::as_str).unwrap_or_default();
    if token_matches(expected_token, supplied) { Ok(false) } else { Err(Refusal::token_required()) }
}

/// One freeze_dump slot on the bridge: busy while a dump runs and for 10 s after a successful one.
#[derive(Debug, Default)]
pub(crate) struct FreezeDumpGate {
    in_flight: bool,
    last_success_ms: Option<u64>,
}

impl FreezeDumpGate {
    pub(crate) const fn new() -> Self {
        Self { in_flight: false, last_success_ms: None }
    }

    /// `Err(retry_after_ms)` while busy.
    pub(crate) fn try_begin(&mut self, now_ms: u64) -> Result<(), u64> {
        if self.in_flight {
            return Err(FREEZE_DUMP_MIN_INTERVAL_MS);
        }
        if let Some(last) = self.last_success_ms {
            let elapsed = now_ms.saturating_sub(last);
            if elapsed < FREEZE_DUMP_MIN_INTERVAL_MS {
                return Err(FREEZE_DUMP_MIN_INTERVAL_MS - elapsed);
            }
        }
        self.in_flight = true;
        Ok(())
    }

    /// A failed dump releases the slot without starting the 10 s interval.
    pub(crate) fn finish(&mut self, now_ms: u64, succeeded: bool) {
        self.in_flight = false;
        if succeeded {
            self.last_success_ms = Some(now_ms);
        }
    }
}

static FREEZE_DUMP_GATE: Mutex<FreezeDumpGate> = Mutex::new(FreezeDumpGate::new());

/// Releases the bridge dump slot on every exit path, a panicking dump included (as a failure).
struct FreezeDumpSlot {
    succeeded: bool,
}

impl Drop for FreezeDumpSlot {
    fn drop(&mut self) {
        FREEZE_DUMP_GATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
            .finish(monotonic_ms(), self.succeeded);
    }
}

/// Runs a bridge freeze dump under the slot. The in-app button calls the handler directly.
pub(crate) fn gated_freeze_dump(dump: impl FnOnce() -> (&'static str, String)) -> Result<(&'static str, String), Refusal> {
    FREEZE_DUMP_GATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        .try_begin(monotonic_ms())
        .map_err(Refusal::rate_limited)?;
    let mut slot = FreezeDumpSlot { succeeded: false };
    let response = dump();
    slot.succeeded = status_number(response.0) == 200;
    drop(slot);
    Ok(response)
}

/// Sliding one-second windows for validly named freeze events (shape errors never get here).
#[derive(Debug, Default)]
pub(crate) struct FreezeEventGate {
    limited: VecDeque<u64>,
    all: VecDeque<u64>,
}

impl FreezeEventGate {
    pub(crate) const fn new() -> Self {
        Self { limited: VecDeque::new(), all: VecDeque::new() }
    }

    /// `Err(retry_after_ms)` when over a limit; a refused event consumes nothing.
    pub(crate) fn admit(&mut self, now_ms: u64, event: &str) -> Result<(), u64> {
        for window in [&mut self.limited, &mut self.all] {
            while window.front().is_some_and(|&at| now_ms.saturating_sub(at) >= WINDOW_MS) {
                window.pop_front();
            }
        }
        let retry = |window: &VecDeque<u64>| {
            window.front().map_or(1, |&at| WINDOW_MS.saturating_sub(now_ms.saturating_sub(at)).max(1))
        };
        if self.all.len() >= FREEZE_EVENT_MAX_PER_SECOND_ALL_NAMES {
            return Err(retry(&self.all));
        }
        let exempt = FREEZE_EVENT_RATE_EXEMPT.contains(&event);
        if !exempt && self.limited.len() >= FREEZE_EVENT_MAX_PER_SECOND {
            return Err(retry(&self.limited));
        }
        self.all.push_back(now_ms);
        if !exempt {
            self.limited.push_back(now_ms);
        }
        Ok(())
    }
}

static FREEZE_EVENT_GATE: Mutex<FreezeEventGate> = Mutex::new(FreezeEventGate::new());

pub(crate) fn admit_freeze_event(event: &str) -> Result<(), Refusal> {
    FREEZE_EVENT_GATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        .admit(monotonic_ms(), event)
        .map_err(Refusal::rate_limited)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque as Bytes;

    /// In-memory request source; reading past the supplied bytes panics when `strict`, which
    /// proves a decision was made without reading the body.
    struct Input {
        data: Bytes<u8>,
        strict: bool,
        per_read: usize,
        delay: Duration,
    }

    impl Input {
        fn new(text: &str) -> Self {
            Self { data: text.bytes().collect(), strict: false, per_read: usize::MAX, delay: Duration::ZERO }
        }
        fn strict(text: &str) -> Self {
            Self { strict: true, ..Self::new(text) }
        }
    }

    impl Read for Input {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.delay);
            if self.data.is_empty() {
                assert!(!self.strict, "the body must not be read");
                return Ok(0);
            }
            let count = buffer.len().min(self.per_read).min(self.data.len());
            for slot in buffer.iter_mut().take(count) {
                *slot = self.data.pop_front().unwrap();
            }
            Ok(count)
        }
    }

    impl BridgeInput for Input {
        fn bound_next_read(&mut self, _remaining: Duration) {}
    }

    /// Endless trickle: one header byte per read.
    struct Trickle;

    impl Read for Trickle {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(Duration::from_millis(20));
            buffer[0] = b'a';
            Ok(1)
        }
    }

    impl BridgeInput for Trickle {
        fn bound_next_read(&mut self, _remaining: Duration) {}
    }

    const PORT: u16 = 51234;

    fn deadline() -> Instant {
        Instant::now() + REQUEST_DEADLINE
    }

    fn head(lines: &[&str]) -> RequestHead {
        let text = format!("POST /agent/navigate HTTP/1.1\r\n{}\r\n\r\n", lines.join("\r\n"));
        match read_head(&mut Input::new(&text), deadline()) {
            HeadRead::Head { head, .. } => head,
            _ => panic!("head did not parse: {text}"),
        }
    }

    fn request(method: &str, path: &str, headers: &[&str], body: &str) -> String {
        let mut text = format!("{method} {path} HTTP/1.1\r\n");
        for header in headers {
            text.push_str(header);
            text.push_str("\r\n");
        }
        text.push_str("\r\n");
        text.push_str(body);
        text
    }

    fn served(input: &mut Input) -> String {
        answer(input, PORT, deadline(), |method, path, body| {
            ("200 OK", json!({"method": method, "path": path, "body": body}).to_string())
        }).expect("answered").text
    }

    fn status_line(reply: &str) -> &str {
        reply.split("\r\n").next().unwrap()
    }

    fn reply_body(reply: &str) -> Value {
        serde_json::from_str(reply.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    }

    fn header_value<'a>(reply: &'a str, name: &str) -> Option<&'a str> {
        reply.split("\r\n\r\n").next().unwrap().split("\r\n").skip(1)
            .find_map(|line| line.split_once(": ").filter(|(header, _)| header.eq_ignore_ascii_case(name)).map(|(_, value)| value))
    }

    fn host() -> String {
        format!("Host: 127.0.0.1:{PORT}")
    }

    #[test]
    fn wp0358_host_rules() {
        for good in [format!("Host: 127.0.0.1:{PORT}"), format!("Host: localhost:{PORT}"), format!("host: LOCALHOST:{PORT}")] {
            assert_eq!(check_host(&head(&[&good]), PORT), Ok(()), "{good}");
        }
        let missing = check_host(&head(&[]), PORT).unwrap_err();
        assert_eq!((missing.code, missing.status), ("host_refused", "400 Bad Request"));
        let duplicate = check_host(&head(&[&host(), &host()]), PORT).unwrap_err();
        assert_eq!((duplicate.code, duplicate.status), ("host_refused", "400 Bad Request"));
        for other in [format!("evil.example:{PORT}"), format!("127.0.0.1:{}", PORT + 1), format!("[::1]:{PORT}"), "127.0.0.1".to_string(), "localhost".to_string()] {
            let refusal = check_host(&head(&[&format!("Host: {other}")]), PORT).unwrap_err();
            assert_eq!((refusal.code, refusal.status), ("host_refused", "421 Misdirected Request"), "{other}");
            assert_eq!(refusal.host.as_deref(), Some(other.as_str()));
        }
        // Through the whole request order: refused before the route runs.
        let reply = served(&mut Input::new(&request("GET", "/agent/health", &[&format!("Host: evil.example:{PORT}")], "")));
        assert!(status_line(&reply).ends_with("421 Misdirected Request"));
        assert_eq!(reply_body(&reply)["code"], "host_refused");
        let reply = served(&mut Input::new(&request("GET", "/agent/health", &[], "")));
        assert!(status_line(&reply).ends_with("400 Bad Request"));
        assert_eq!(reply_body(&reply)["code"], "host_refused");
    }

    #[test]
    fn wp0358_origin_rules_release_and_debug() {
        assert_eq!(allowed_origins_for(false), ["http://tauri.localhost"]);
        assert_eq!(allowed_origins_for(true), ["http://tauri.localhost", "http://localhost:1420"]);
        assert_eq!(allowed_origins(), allowed_origins_for(cfg!(debug_assertions)));
        let release = allowed_origins_for(false);
        let debug = allowed_origins_for(true);
        assert_eq!(check_origin(&head(&[]), release), Ok(None));
        assert_eq!(check_origin(&head(&["Origin: http://tauri.localhost"]), release), Ok(Some("http://tauri.localhost")));
        assert_eq!(check_origin(&head(&["Origin: http://localhost:1420"]), debug), Ok(Some("http://localhost:1420")));
        assert_eq!(check_origin(&head(&["Origin: http://localhost:1420"]), release).unwrap_err().code, "origin_refused");
        for foreign in ["http://evil.example", "null", "https://tauri.localhost", "http://tauri.localhost/", "HTTP://TAURI.LOCALHOST", "http://tauri.localhost:80"] {
            for list in [release, debug] {
                let refusal = check_origin(&head(&[&format!("Origin: {foreign}")]), list).unwrap_err();
                assert_eq!((refusal.code, refusal.status), ("origin_refused", "403 Forbidden"), "{foreign}");
            }
        }
        let twice = check_origin(&head(&["Origin: http://tauri.localhost", "Origin: http://tauri.localhost"]), release).unwrap_err();
        assert_eq!(twice.code, "origin_refused");
        // OPTIONS included, with no CORS header for the foreign origin.
        let reply = served(&mut Input::new(&request("OPTIONS", "/agent/freeze_event", &[&host(), "Origin: http://evil.example"], "")));
        assert!(status_line(&reply).ends_with("403 Forbidden"));
        assert_eq!(reply_body(&reply)["code"], "origin_refused");
        assert!(header_value(&reply, "Access-Control-Allow-Origin").is_none());
    }

    #[test]
    fn wp0358_cors_headers_echo_only_allowed_origin() {
        let app = "http://tauri.localhost";
        let reply = served(&mut Input::new(&request("OPTIONS", "/agent/freeze_event", &[&host(), &format!("Origin: {app}")], "")));
        assert_eq!(status_line(&reply), "HTTP/1.1 204 No Content");
        assert_eq!(header_value(&reply, "Access-Control-Allow-Origin"), Some(app));
        assert_eq!(header_value(&reply, "Vary"), Some("Origin"));
        assert_eq!(header_value(&reply, "Access-Control-Allow-Methods"), Some("GET, POST, OPTIONS"));
        assert_eq!(header_value(&reply, "Access-Control-Allow-Headers"), Some("Content-Type"));
        assert_eq!(header_value(&reply, "Access-Control-Max-Age"), Some("86400"));
        let body = r#"{"event":"worker_alive"}"#;
        let post = served(&mut Input::new(&request("POST", "/agent/freeze_event",
            &[&host(), &format!("Origin: {app}"), &format!("Content-Length: {}", body.len())], body)));
        assert_eq!(status_line(&post), "HTTP/1.1 200 OK");
        assert_eq!(header_value(&post, "Access-Control-Allow-Origin"), Some(app));
        assert_eq!(reply_body(&post)["body"], body);
        // Refusals to the app origin carry the echo too.
        let refused = served(&mut Input::new(&request("POST", "/agent/navigate",
            &[&host(), &format!("Origin: {app}"), "Content-Length: 16385"], "")));
        assert!(status_line(&refused).ends_with("413 Payload Too Large"));
        assert_eq!(header_value(&refused, "Access-Control-Allow-Origin"), Some(app));
        // No Origin: no CORS header at all.
        let plain = served(&mut Input::new(&request("GET", "/agent/health", &[&host()], "")));
        assert_eq!(status_line(&plain), "HTTP/1.1 200 OK");
        assert!(!plain.to_ascii_lowercase().contains("access-control"));
        assert!(header_value(&plain, "Vary").is_none());
        assert_eq!(cors_headers(None), "");
        let wildcard = concat!("Access-Control-Allow-Origin", ": *");
        for reply in [reply, post, refused, plain] {
            assert!(!reply.contains(wildcard));
        }
    }

    #[test]
    fn wp0358_no_wildcard_cors_in_sources() {
        let needle = concat!("Access-Control-Allow-Origin", ": *");
        let mut pending = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut scanned = 0;
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    scanned += 1;
                    let text = std::fs::read_to_string(&path).unwrap();
                    assert!(!text.contains(needle), "{} sends a wildcard cross-origin header", path.display());
                }
            }
        }
        assert!(scanned > 10, "the source scan found the sources");
    }

    #[test]
    fn wp0358_body_caps_at_limit_and_over() {
        let at = |length: usize, path: &str| body_length(&head(&[&format!("Content-Length: {length}")]), path);
        assert_eq!(at(16_384, "/agent/navigate"), Ok(16_384));
        let over = at(16_385, "/agent/navigate").unwrap_err();
        assert_eq!((over.code, over.status, over.content_length), ("body_too_large", "413 Payload Too Large", Some(16_385)));
        assert_eq!(at(131_072, "/agent/command"), Ok(131_072));
        assert_eq!(at(131_073, "/agent/command").unwrap_err().code, "body_too_large");
        assert_eq!(at(16_385, "/agent/ui_audit").unwrap_err().code, "body_too_large");
        assert_eq!(at(16_385, "/agent/unknown").unwrap_err().code, "body_too_large");
        // A claimed size far beyond memory is refused from the header alone.
        for huge in ["18446744073709551615", "99999999999999999999999999"] {
            let refusal = body_length(&head(&[&format!("Content-Length: {huge}")]), "/agent/navigate").unwrap_err();
            assert_eq!(refusal.code, "body_too_large", "{huge}");
        }
        // Decided before any body byte is read: the strict input panics on a body read.
        for (path, length) in [("/agent/navigate", 16_385), ("/agent/command", 131_073), ("/agent/freeze_dump", 1_u64 << 40)] {
            let reply = served(&mut Input::strict(&request("POST", path, &[&host(), &format!("Content-Length: {length}")], "")));
            assert!(status_line(&reply).ends_with("413 Payload Too Large"), "{path}");
            assert_eq!(reply_body(&reply)["code"], "body_too_large");
        }
        // Exactly at the cap the whole body reaches the route.
        let body = format!("{{\"pad\":\"{}\"}}", "x".repeat(16_384 - 10));
        assert_eq!(body.len(), 16_384);
        let reply = served(&mut Input::new(&request("POST", "/agent/navigate", &[&host(), "Content-Length: 16384"], &body)));
        assert_eq!(status_line(&reply), "HTTP/1.1 200 OK");
        assert_eq!(reply_body(&reply)["body"].as_str().unwrap().len(), 16_384);
        let body = "y".repeat(131_072);
        let reply = served(&mut Input::new(&request("POST", "/agent/command", &[&host(), "Content-Length: 131072"], &body)));
        assert_eq!(status_line(&reply), "HTTP/1.1 200 OK");
    }

    #[test]
    fn wp0358_transfer_encoding_and_content_length_rules() {
        let refusal = body_length(&head(&["Transfer-Encoding: chunked"]), "/agent/navigate").unwrap_err();
        assert_eq!((refusal.code, refusal.status), ("length_required", "411 Length Required"));
        let refusal = body_length(&head(&["Content-Length: 5", "Transfer-Encoding: chunked"]), "/agent/navigate").unwrap_err();
        assert_eq!(refusal.code, "length_required");
        for bad in [&["Content-Length: 2", "Content-Length: 2"][..], &["Content-Length: abc"], &["Content-Length: -1"],
            &["Content-Length: 1 2"], &["Content-Length: +5"], &["Content-Length:"]] {
            let refusal = body_length(&head(bad), "/agent/navigate").unwrap_err();
            assert_eq!((refusal.code, refusal.status), ("bad_request", "400 Bad Request"), "{bad:?}");
        }
        // Neither header: an empty body, as today; stray bytes are not read as a body.
        assert_eq!(body_length(&head(&[]), "/agent/navigate"), Ok(0));
        let reply = served(&mut Input::new(&request("POST", "/agent/freeze_dump", &[&host()], "{\"x\":1}")));
        assert_eq!(reply_body(&reply)["body"], "");
        let reply = served(&mut Input::strict(&request("POST", "/agent/navigate", &[&host(), "Transfer-Encoding: chunked"], "")));
        assert!(status_line(&reply).ends_with("411 Length Required"));
        // A body shorter than its Content-Length is refused, never padded.
        let reply = served(&mut Input::new(&request("POST", "/agent/navigate", &[&host(), "Content-Length: 10"], "{}")));
        assert_eq!(reply_body(&reply)["code"], "bad_request");
        // Malformed request lines.
        for line in ["GET /agent/health\r\n\r\n", "get /agent/health HTTP/1.1\r\n\r\n", "GET  /agent/health HTTP/1.1\r\n\r\n",
            "GET /agent/health FTP/1.0\r\n\r\n", "GET /agent/health HTTP/1.1\r\nno colon here\r\n\r\n",
            "GET /agent/health HTTP/1.1\r\nX: a\r\n folded\r\n\r\n"] {
            let reply = served(&mut Input::new(line));
            assert_eq!(reply_body(&reply)["code"], "bad_request", "{line:?}");
        }
        // Bare LF line ends are still read.
        let reply = served(&mut Input::new(&format!("GET /agent/health HTTP/1.1\nHost: localhost:{PORT}\n\n")));
        assert_eq!(status_line(&reply), "HTTP/1.1 200 OK");
    }

    #[test]
    fn wp0358_header_caps_bytes_and_lines() {
        let big = format!("X-Pad: {}", "p".repeat(MAX_HEADER_BYTES));
        let reply = served(&mut Input::new(&request("GET", "/agent/health", &[&host(), &big], "")));
        assert!(status_line(&reply).ends_with("431 Request Header Fields Too Large"));
        assert_eq!(reply_body(&reply)["code"], "headers_too_large");
        // Just within 16,384 bytes of request line plus headers.
        let line = "GET /agent/health HTTP/1.1\r\n";
        let host_line = format!("{}\r\n", host());
        let fill = MAX_HEADER_BYTES - line.len() - host_line.len() - "X-Pad: \r\n".len();
        let within = format!("{line}{host_line}X-Pad: {}\r\n\r\n", "p".repeat(fill));
        assert_eq!(within.len(), MAX_HEADER_BYTES + 2);
        assert_eq!(status_line(&served(&mut Input::new(&within))), "HTTP/1.1 200 OK");
        let over = format!("{line}{host_line}X-Pad: {}\r\n\r\n", "p".repeat(fill + 1));
        assert!(status_line(&served(&mut Input::new(&over))).ends_with("431 Request Header Fields Too Large"));
        let mut lines: Vec<String> = vec![host()];
        lines.extend((1..MAX_HEADER_LINES).map(|n| format!("X-{n}: v")));
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(refs.len(), 100);
        assert_eq!(status_line(&served(&mut Input::new(&request("GET", "/agent/health", &refs, "")))), "HTTP/1.1 200 OK");
        lines.push("X-101: v".to_string());
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let reply = served(&mut Input::new(&request("GET", "/agent/health", &refs, "")));
        assert_eq!(reply_body(&reply)["code"], "headers_too_large");
        // An endless header stream stops at the cap instead of growing.
        let mut endless = Input::new(&format!("GET /agent/health HTTP/1.1\r\nX: {}", "z".repeat(10 * MAX_HEADER_BYTES)));
        endless.per_read = 512;
        assert!(matches!(read_head(&mut endless, deadline()), HeadRead::Refused(refusal) if refusal.code == "headers_too_large"));
        assert!(endless.data.len() > 8 * MAX_HEADER_BYTES, "reading stopped near the cap");
    }

    #[test]
    fn wp0358_request_deadline_with_trickling_reader() {
        let started = Instant::now();
        let outcome = read_head(&mut Trickle, Instant::now() + Duration::from_millis(200));
        assert!(matches!(outcome, HeadRead::Refused(ref refusal) if refusal.code == "request_timeout" && refusal.status == "408 Request Timeout"));
        assert!(started.elapsed() < Duration::from_secs(2));
        // A body that trickles past the deadline is refused too.
        let mut slow = Input::new(&request("POST", "/agent/navigate", &[&host(), "Content-Length: 200"], &"b".repeat(200)));
        slow.per_read = 64;
        slow.delay = Duration::from_millis(40);
        let reply = answer(&mut slow, PORT, Instant::now() + Duration::from_millis(100), |_, _, _| ("200 OK", String::new())).unwrap();
        assert!(status_line(&reply.text).ends_with("408 Request Timeout"));
        assert!(reply.drain);
        // A permit held by a connection that times out is released when the thread ends.
        let permits = ConnectionPermits::new(MAX_CONNECTIONS);
        let permit = permits.try_acquire().unwrap();
        assert_eq!(permit.deadline() - permit.accepted_at, REQUEST_DEADLINE);
        std::thread::spawn(move || {
            let _permit = permit;
            let _ = read_head(&mut Trickle, Instant::now() + Duration::from_millis(60));
        }).join().unwrap();
        assert_eq!(permits.in_flight(), 0);
    }

    #[test]
    fn wp0358_connection_permits_16_17_and_release() {
        let permits = ConnectionPermits::new(MAX_CONNECTIONS);
        let held: Vec<ConnectionPermit> = (0..16).map(|_| permits.try_acquire().expect("one of 16")).collect();
        assert_eq!(permits.in_flight(), 16);
        assert!(permits.try_acquire().is_none(), "the 17th is refused");
        drop(held);
        assert_eq!(permits.in_flight(), 0);
        let again = permits.try_acquire().expect("served again after the 16 close");
        // Released when the holding thread panics.
        let handle = std::thread::spawn(move || {
            let _permit = again;
            panic!("connection thread panicked");
        });
        assert!(handle.join().is_err());
        assert_eq!(permits.in_flight(), 0);
        // The 17th connection's refusal on a real loopback socket: 503, Retry-After 1, closed.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client.write_all(b"GET /agent/health HTTP/1.1\r\n\r\n").unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let started = Instant::now();
        refuse_connection(&mut server, 16);
        assert!(started.elapsed() < Duration::from_secs(1), "the accept thread never waits");
        drop(server);
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut text = String::new();
        let _ = client.read_to_string(&mut text);
        assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"), "{text}");
        assert_eq!(header_value(&text, "Retry-After"), Some("1"));
        let body = reply_body(&text);
        assert_eq!((body["code"].as_str(), body["retry_after_ms"].as_u64()), (Some("too_many_connections"), Some(1000)));
    }

    #[test]
    fn wp0358_freeze_dump_slot() {
        let mut gate = FreezeDumpGate::new();
        assert_eq!(gate.try_begin(0), Ok(()));
        assert_eq!(gate.try_begin(5), Err(10_000), "a dump is in flight");
        gate.finish(100, false);
        assert_eq!(gate.try_begin(200), Ok(()), "a failed dump released the slot");
        gate.finish(1_000, true);
        assert_eq!(gate.try_begin(1_001), Err(9_999));
        assert_eq!(gate.try_begin(10_999), Err(1));
        assert_eq!(gate.try_begin(11_000), Ok(()), "after 10 s it succeeds again");
        gate.finish(11_500, true);
        assert!(gate.try_begin(12_000).is_err());
        // Through the global slot: a failing dump (503 before the app is ready) never blocks.
        for _ in 0..3 {
            let response = gated_freeze_dump(|| ("503 Service Unavailable", "{}".to_string())).unwrap();
            assert_eq!(response.0, "503 Service Unavailable");
        }
        // A panicking dump releases the slot as a failure.
        assert!(std::panic::catch_unwind(|| gated_freeze_dump(|| panic!("dump panicked"))).is_err());
        assert!(gated_freeze_dump(|| ("500 Internal Server Error", String::new())).is_ok());
        let refusal = Refusal::rate_limited(9_999);
        assert_eq!((refusal.status, refusal.retry_after_ms), ("429 Too Many Requests", Some(9_999)));
        let reply = http_response(refusal.status, &refusal.body(), None);
        assert_eq!(header_value(&reply, "Retry-After"), Some("10"));
    }

    #[test]
    fn wp0358_freeze_event_window() {
        let mut gate = FreezeEventGate::new();
        assert_eq!(gate.admit(0, "worker_alive"), Ok(()));
        assert_eq!(gate.admit(3, "heartbeat_source_acknowledged"), Ok(()));
        assert_eq!(gate.admit(500, "worker_alive"), Err(500), "third limited event within 1,000 ms");
        assert_eq!(gate.admit(999, "heartbeat_source_acknowledged"), Err(1));
        assert_eq!(gate.admit(1_000, "worker_alive"), Ok(()), "the first left the window");
        assert_eq!(gate.admit(1_002, "worker_alive"), Err(1));
        assert_eq!(gate.admit(1_003, "worker_alive"), Ok(()));
        // Freeze evidence is exempt from the 2-a-second window...
        let mut gate = FreezeEventGate::new();
        gate.admit(0, "worker_alive").unwrap();
        gate.admit(0, "heartbeat_source_acknowledged").unwrap();
        for at in 1..=9 {
            assert_eq!(gate.admit(at, "freeze_detected"), Ok(()));
            assert_eq!(gate.admit(at, "freeze_recovered"), Ok(()));
        }
        // ...but not from the overall ceiling of 20 a second (2 heartbeat + 18 freeze events).
        assert_eq!(gate.admit(11, "freeze_detected"), Err(989));
        assert_eq!(gate.admit(11, "worker_alive"), Err(989));
        assert_eq!(gate.admit(1_000, "freeze_detected"), Ok(()), "two left the window at 1,000 ms");
        // Refused events consume nothing.
        let mut gate = FreezeEventGate::new();
        gate.admit(0, "worker_alive").unwrap();
        gate.admit(0, "worker_alive").unwrap();
        for at in 1..50 {
            assert!(gate.admit(at, "worker_alive").is_err());
        }
        assert_eq!(gate.admit(1_000, "worker_alive"), Ok(()));
        assert_eq!(gate.admit(1_000, "worker_alive"), Ok(()));
        assert_eq!(FREEZE_EVENT_NAMES.len(), 4);
        assert!(FREEZE_EVENT_RATE_EXEMPT.iter().all(|name| FREEZE_EVENT_NAMES.contains(name)));
        // The limited and exempt lists split the four names exactly.
        let mut split: Vec<&str> = FREEZE_EVENT_RATE_LIMITED.iter().chain(FREEZE_EVENT_RATE_EXEMPT).copied().collect();
        split.sort_unstable();
        let mut names = FREEZE_EVENT_NAMES.to_vec();
        names.sort_unstable();
        assert_eq!(split, names);
        assert!(FREEZE_EVENT_RATE_LIMITED.iter().all(|name| !FREEZE_EVENT_RATE_EXEMPT.contains(name)));
    }

    const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn key(seat: &str) -> String {
        format!("vvseat1.{seat}.{SECRET}")
    }

    #[test]
    fn wp0358_seat_key_parse() {
        assert_eq!(parse_seat_key(&key("agent-1")), Some(SeatKey { seat: "agent-1", secret: SECRET }));
        assert!(parse_seat_key(&key("ab")).is_some());
        assert!(parse_seat_key(&key(&format!("a{}", "b".repeat(30)))).is_some());
        for bad in [
            key("a"), key(&format!("a{}", "b".repeat(31))), key("1agent"), key("Agent"), key("agent_1"), key("-agent"),
            format!("vvseat2.agent-1.{SECRET}"), format!("vvseat1.agent-1.{}", &SECRET[1..]),
            format!("vvseat1.agent-1.{SECRET}0"), format!("vvseat1.agent-1.{}", SECRET.to_uppercase()),
            format!("vvseat1.agent-1.{SECRET}.extra"), "vvseat1.agent-1".to_string(), String::new(),
            format!("vvseat1.agent-1.{}", "g".repeat(64)),
        ] {
            assert_eq!(parse_seat_key(&bad), None, "{bad}");
        }
        assert_eq!(seat_key_sha256("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn wp0358_empty_registry_refuses_every_seat() {
        assert_eq!(SEAT_ALLOWED_COMMANDS, ["sourcebook.status", "sourcebook.lookup", "sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.pictures.review", "sourcebook.run.status", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.calendar.resolve", "sourcebook.site.finding", "sourcebook.frames.list", "sourcebook.frames.evidence.list", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.resume", "sourcebook.job.file", "sourcebook.task.list", "sourcebook.task.save"]);
        for candidate in [key("agent-1"), "nonsense".to_string(), String::new()] {
            assert_eq!(verify_seat(&SeatRegistry::empty(), &candidate, None).unwrap_err().code, "seat_refused");
            let mut request = json!({"seat_key": candidate, "actor_id": "agent-1", "command": "jobs_list"});
            let refusal = command_credentials(&mut request, Some("token"), &SeatRegistry::empty(), &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut None).unwrap_err();
            assert_eq!((refusal.code, refusal.status), ("seat_refused", "403 Forbidden"));
            assert!(!refusal.body().contains(&candidate) || candidate.is_empty());
        }
        let mut request = json!({"seat_key": 7, "command": "jobs_list"});
        assert_eq!(command_credentials(&mut request, Some("token"), &SeatRegistry::empty(), &SeatLimiter::new(), &[], &mut None).unwrap_err().code, "seat_refused");
    }

    #[test]
    fn wp0358_one_seat_registry_rules() {
        let good = key("agent-1");
        let record = |enabled| SeatRecord { seat: "agent-1".into(), key_sha256: seat_key_sha256(&good), enabled, created_at_ms: 1 };
        let registry = SeatRegistry::with_seats(vec![record(true)]);
        assert_eq!(verify_seat(&registry, &good, None), Ok("agent-1".to_string()));
        assert_eq!(verify_seat(&registry, &good, Some(&json!("agent-1"))), Ok("agent-1".to_string()));
        let wrong_secret = format!("vvseat1.agent-1.{}", "f".repeat(64));
        assert_eq!(verify_seat(&registry, &wrong_secret, None).unwrap_err().code, "seat_refused");
        assert_eq!(verify_seat(&registry, &key("agent-2"), None).unwrap_err().code, "seat_refused");
        let disabled = SeatRegistry::with_seats(vec![record(false)]);
        assert_eq!(verify_seat(&disabled, &good, None).unwrap_err().code, "seat_refused");
        for other in [json!("agent-2"), json!(""), json!(5)] {
            let refusal = verify_seat(&registry, &good, Some(&other)).unwrap_err();
            assert_eq!((refusal.code, refusal.status), ("actor_mismatch", "403 Forbidden"), "{other}");
        }
        // Commands outside the allow-list: every command is not_permitted.
        for command in ["jobs_list", "operation.get", "queue.pause", ""] {
            let mut request = json!({"seat_key": good, "command": command});
            let refusal = command_credentials(&mut request, Some("token"), &registry, &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut None).unwrap_err();
            assert_eq!((refusal.code, refusal.status), ("not_permitted", "403 Forbidden"), "{command}");
        }
        // With a command allowed (as WP-0366 will), the actor defaults to the seat name, verified.
        let mut request = json!({"seat_key": good, "command": "jobs_list"});
        assert_eq!(command_credentials(&mut request, Some("token"), &registry, &SeatLimiter::new(), &["jobs_list"], &mut None), Ok(true));
        assert_eq!(request["actor_id"], "agent-1");
        let mut request = json!({"seat_key": good, "command": "jobs_list", "actor_id": "agent-9"});
        assert_eq!(command_credentials(&mut request, Some("token"), &registry, &SeatLimiter::new(), &["jobs_list"], &mut None).unwrap_err().code, "actor_mismatch");
        // Full token: actor self-declared, unverified; compared in constant time.
        let mut request = json!({"bridge_token": "token", "actor_id": "someone", "command": "jobs_list"});
        assert_eq!(command_credentials(&mut request, Some("token"), &registry, &SeatLimiter::new(), &[], &mut None), Ok(false));
        assert_eq!(request["actor_id"], "someone");
        for supplied in [json!("tokenx"), json!(""), json!("tokeN"), json!(1)] {
            let mut request = json!({"bridge_token": supplied, "command": "jobs_list"});
            assert_eq!(command_credentials(&mut request, Some("token"), &registry, &SeatLimiter::new(), &[], &mut None).unwrap_err().code, "token_required");
        }
        assert_eq!(command_credentials(&mut json!({"command": "jobs_list"}), Some("token"), &registry, &SeatLimiter::new(), &[], &mut None).unwrap_err().code, "token_required");
        assert_eq!(command_credentials(&mut json!({"bridge_token": ""}), Some(""), &registry, &SeatLimiter::new(), &[], &mut None).unwrap_err().code, "token_required");
        assert_eq!(command_credentials(&mut json!({"bridge_token": "t"}), None, &registry, &SeatLimiter::new(), &[], &mut None).unwrap_err().code, "token_required");
        // Both credentials, or a non-object body: bad_request.
        let mut both = json!({"bridge_token": "token", "seat_key": good, "command": "jobs_list"});
        let refusal = command_credentials(&mut both, Some("token"), &registry, &SeatLimiter::new(), &["jobs_list"], &mut None).unwrap_err();
        assert_eq!((refusal.code, refusal.status), ("bad_request", "400 Bad Request"));
        assert_eq!(command_credentials(&mut json!([1]), Some("token"), &registry, &SeatLimiter::new(), &[], &mut None).unwrap_err().code, "bad_request");
        for refusal in [refusal, Refusal::seat_refused(), Refusal::actor_mismatch(), Refusal::not_permitted()] {
            assert!(!refusal.body().contains(SECRET) && !refusal.body().contains("token\""));
        }
    }

    #[test]
    fn wp0358_token_gate_rules() {
        assert_eq!(token_gate(r#"{"bridge_token":"secret","page":"jobs"}"#, Some("secret")), Ok(()));
        for body in [r#"{}"#, r#"{"bridge_token":""}"#, r#"{"bridge_token":"wrong"}"#, r#"{"bridge_token":"secretx"}"#,
            r#"{"bridge_token":7}"#, &format!(r#"{{"seat_key":"{}"}}"#, key("agent-1"))] {
            let refusal = token_gate(body, Some("secret")).unwrap_err();
            assert_eq!((refusal.code, refusal.status), ("token_required", "403 Forbidden"), "{body}");
            assert!(!refusal.body().contains("secret"));
        }
        for body in ["", "not json", "[]", "\"text\"", "5"] {
            let refusal = token_gate(body, Some("secret")).unwrap_err();
            assert_eq!((refusal.code, refusal.status), ("bad_request", "400 Bad Request"), "{body}");
        }
        assert_eq!(token_gate(r#"{"bridge_token":""}"#, Some("")).unwrap_err().code, "token_required");
        assert!(!token_matches(None, ""));
        assert!(token_matches(Some("abc"), "abc"));
        assert!(!token_matches(Some("abc"), "abd"));
    }

    #[test]
    fn wp0358_refusal_body_and_codes() {
        let cases = [
            (Refusal::token_required(), "token_required", 403, false),
            (Refusal::seat_refused(), "seat_refused", 403, false),
            (Refusal::not_permitted(), "not_permitted", 403, false),
            (Refusal::actor_mismatch(), "actor_mismatch", 403, false),
            (Refusal::host_missing(None), "host_refused", 400, false),
            (Refusal::host_other("evil.example:1"), "host_refused", 421, false),
            (Refusal::origin_refused("http://evil.example"), "origin_refused", 403, false),
            (Refusal::body_too_large(Some(16_385), MAX_BODY_BYTES), "body_too_large", 413, false),
            (Refusal::headers_too_large(), "headers_too_large", 431, false),
            (Refusal::length_required(), "length_required", 411, false),
            (Refusal::bad_request("Send a JSON object."), "bad_request", 400, false),
            (Refusal::request_timeout(), "request_timeout", 408, false),
            (Refusal::rate_limited(250), "rate_limited", 429, true),
            (Refusal::too_many_connections(16), "too_many_connections", 503, true),
            (Refusal::unknown_event(), "unknown_event", 400, false),
        ];
        for (refusal, code, status, retry) in cases {
            assert_eq!((refusal.code, refusal.status_number()), (code, status));
            let body: Value = serde_json::from_str(&refusal.body()).unwrap();
            assert_eq!(body["code"], code);
            assert!(body["error"].as_str().is_some_and(|error| !error.is_empty()));
            assert_eq!(body.get("retry_after_ms").is_some(), retry, "{code}");
            let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
            assert!(keys.len() == 2 + usize::from(retry), "{code}: {keys:?}");
            let reply = http_response(refusal.status, &refusal.body(), None);
            assert_eq!(header_value(&reply, "Retry-After").is_some(), retry, "{code}");
        }
        assert_eq!(Refusal::unknown_event().body(),
            json!({"error": "unsupported freeze/heartbeat event", "code": "unknown_event"}).to_string());
        assert_eq!(retry_after_seconds("503 Service Unavailable", r#"{"error":"app handle unavailable"}"#), None);
        assert_eq!(retry_after_seconds("200 OK", r#"{"retry_after_ms":5}"#), None);
        assert_eq!(retry_after_seconds("429 Too Many Requests", r#"{"retry_after_ms":1001}"#), Some(2));
    }

    #[test]
    fn wp0358_refusal_rows_fields_and_coalescing() {
        let mut coalescer = RefusalCoalescer::default();
        let mut rows = Vec::new();
        let refusal = Refusal::token_required();
        for at in 0..50 {
            record_refusal_with(&mut coalescer, at * 19, &refusal, "POST", "/agent/navigate", |row| rows.push(row));
        }
        assert_eq!(rows.len(), 1, "50 identical refusals within a second give one row");
        assert_eq!(rows[0]["suppressed"], 0);
        record_refusal_with(&mut coalescer, 1_000, &refusal, "POST", "/agent/navigate", |row| rows.push(row));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["suppressed"], 49);
        assert_eq!(rows[1], json!({"code": "token_required", "status": 403, "method": "POST", "route": "/agent/navigate", "suppressed": 49}));
        // At most ten rows a second overall, whatever the codes and paths.
        let mut coalescer = RefusalCoalescer::default();
        let mut written = 0;
        let refusals = [Refusal::token_required(), Refusal::seat_refused(), Refusal::not_permitted(), Refusal::actor_mismatch(),
            Refusal::headers_too_large(), Refusal::length_required(), Refusal::request_timeout(), Refusal::unknown_event()];
        for refusal in &refusals {
            for path in ["/agent/navigate", "/agent/dump"] {
                record_refusal_with(&mut coalescer, 10, refusal, "POST", path, |_| written += 1);
            }
        }
        assert_eq!(written, 10);
        record_refusal_with(&mut coalescer, 1_010, &refusals[7], "POST", "/agent/dump", |row| {
            assert_eq!(row["suppressed"], 1);
            written += 1;
        });
        assert_eq!(written, 11);
        // Field selection: header values only for their own code, never a body or token.
        let row = |refusal: Refusal, method: &str, path: &str| {
            let mut out = Value::Null;
            record_refusal_with(&mut RefusalCoalescer::default(), 0, &refusal, method, path, |row| out = row);
            out
        };
        let long_origin = format!("http://{}", "o".repeat(300));
        let origin = row(Refusal::origin_refused(&long_origin), "GET", "/agent/state");
        assert_eq!(origin["origin"].as_str().unwrap().chars().count(), 128);
        assert!(origin.get("host").is_none() && origin.get("content_length").is_none());
        let host = row(Refusal::host_other("evil.example:1"), "BREW", "/agent/state?x=1");
        assert_eq!((host["host"].as_str(), host["method"].as_str(), host["route"].as_str()), (Some("evil.example:1"), Some("other"), Some("other")));
        assert!(host.get("path").is_none());
        let size = row(Refusal::body_too_large(Some(16_385), MAX_BODY_BYTES), "POST", "/agent/navigate");
        assert_eq!((size["content_length"].as_u64(), size["status"].as_u64()), (Some(16_385), Some(413)));
        let connections = row(Refusal::too_many_connections(16), "unknown", "");
        assert_eq!((connections["in_flight"].as_u64(), connections["route"].as_str()), (Some(16), Some("other")));
        let limited = row(Refusal::rate_limited(400), "POST", "/agent/freeze_event");
        assert_eq!(limited["retry_after_ms"], 400);
        let plain = row(Refusal::token_required(), "POST", "/agent/dump");
        let keys: Vec<&String> = plain.as_object().unwrap().keys().collect();
        assert_eq!(keys.len(), 5, "{keys:?}");
    }

    /// D1: rows written through the real trace writer (with its redaction) keep every field,
    /// `route` included, unredacted.
    #[test]
    fn wp0358_refusal_row_survives_trace_redaction() {
        let _capture_test_guard = crate::DIAGNOSTICS_CAPTURE_TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = crate::AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("ensure dirs");
        let normal = crate::DiagnosticsCaptureStatus::default();
        crate::persist_diagnostics_capture_state(&paths, &normal).expect("persist normal state");
        *crate::diagnostics_capture_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner) = normal;
        let cases = [
            (Refusal::token_required(), "POST", "/agent/navigate"),
            (Refusal::origin_refused("http://evil.example"), "OPTIONS", "/agent/freeze_event"),
            (Refusal::host_other("evil.example:4242"), "GET", "/agent/state"),
            (Refusal::body_too_large(Some(131_073), COMMAND_MAX_BODY_BYTES), "POST", "/agent/command"),
            (Refusal::too_many_connections(16), "unknown", ""),
            (Refusal::rate_limited(400), "POST", "/agent/freeze_dump"),
        ];
        let mut expected = Vec::new();
        for (refusal, method, path) in &cases {
            let mut details = Value::Null;
            record_refusal_with(&mut RefusalCoalescer::default(), 0, refusal, method, path, |row| details = row);
            expected.push(details.clone());
            crate::append_diagnostics_trace_row(&paths, "agent_bridge_refused".to_string(), details, "warn".to_string())
                .expect("persist refusal row");
        }
        let trace = std::fs::read_to_string(crate::diagnostics_trace_file_path(&paths).expect("trace path")).expect("read trace");
        let rows: Vec<Value> = trace.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|row| row["event"] == "agent_bridge_refused")
            .collect();
        assert_eq!(rows.len(), cases.len(), "{trace}");
        for (row, expected) in rows.iter().zip(&expected) {
            let details = &row["details"];
            assert!(!details.to_string().contains("<redacted>"), "{details}");
            for (key, value) in expected.as_object().unwrap() {
                assert_eq!(&details[key], value, "{key} in {details}");
            }
        }
        let routes: Vec<&str> = rows.iter().map(|row| row["details"]["route"].as_str().unwrap()).collect();
        assert_eq!(routes, ["/agent/navigate", "/agent/freeze_event", "/agent/state", "/agent/command", "other", "/agent/freeze_dump"]);
    }

    /// A limiter on injected clocks: monotonic `t` set by the test, wall clock 1,000,000 + t.
    fn clocked() -> (SeatLimiter, Arc<std::sync::atomic::AtomicU64>) {
        let now = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (mono, wall) = (Arc::clone(&now), Arc::clone(&now));
        let limiter = SeatLimiter::with_clocks(
            Box::new(move || mono.load(Ordering::SeqCst)),
            Box::new(move || 1_000_000 + wall.load(Ordering::SeqCst) as i64),
        );
        (limiter, now)
    }

    fn at(limiter: &SeatLimiter, now: &std::sync::atomic::AtomicU64, t: u64, seat: &str) -> Result<Admitted, Refusal> {
        now.store(t, Ordering::SeqCst);
        limiter.admit(seat)
    }

    fn refused(result: Result<Admitted, Refusal>) -> (&'static str, Option<&'static str>, u64, i64) {
        let refusal = result.unwrap_err();
        (refusal.code, refusal.limit, refusal.retry_after_ms.unwrap(), refusal.reset_at_ms.unwrap())
    }

    #[test]
    fn wp0366_limiter_edges() {
        // Row 1: two at t=0, the third refused until 1,000.
        let (limiter, now) = clocked();
        assert_eq!(at(&limiter, &now, 0, "a").unwrap(), Admitted { seat: "a".into(), this_second: 1, this_minute: 59 });
        assert_eq!(at(&limiter, &now, 0, "a").unwrap(), Admitted { seat: "a".into(), this_second: 0, this_minute: 58 });
        assert_eq!(refused(at(&limiter, &now, 0, "a")), ("too_many", Some(LIMIT_PER_SECOND), 1_000, 1_001_000));
        assert_eq!(refused(at(&limiter, &now, 999, "a")), ("too_many", Some(LIMIT_PER_SECOND), 1, 1_001_000));
        assert!(at(&limiter, &now, 1_000, "a").is_ok());
        // Row 4: seats are independent.
        assert!(at(&limiter, &now, 1_000, "b").is_ok() && at(&limiter, &now, 1_000, "b").is_ok());
        assert!(at(&limiter, &now, 1_000, "b").is_err());
        // Row 3: 100 refused calls between 1 and 999 do not move the reset.
        let (limiter, now) = clocked();
        at(&limiter, &now, 0, "a").unwrap();
        at(&limiter, &now, 0, "a").unwrap();
        for t in (1..1_000).step_by(10).take(100) {
            assert_eq!(refused(at(&limiter, &now, t, "a")).1, Some(LIMIT_PER_SECOND));
        }
        assert_eq!(limiter.calls_last_minute("a"), 2, "refused calls are not counted");
        assert!(at(&limiter, &now, 1_000, "a").is_ok());
        // Rows 2 and 5: 60 calls in 30 s, the 61st refused by the minute window with room in the second.
        let (limiter, now) = clocked();
        for call in 0..60u64 {
            let admitted = at(&limiter, &now, call * 500, "a").unwrap();
            assert_eq!(admitted.this_minute, 59 - call as usize);
        }
        assert_eq!(limiter.calls_last_minute("a"), 60);
        assert_eq!(limiter.last_call_wall_ms("a"), Some(1_029_500));
        assert_eq!(refused(at(&limiter, &now, 30_000, "a")), ("too_many", Some(LIMIT_PER_MINUTE), 30_000, 1_060_000));
        assert_eq!(refused(at(&limiter, &now, 59_999, "a")), ("too_many", Some(LIMIT_PER_MINUTE), 1, 1_060_000));
        assert!(at(&limiter, &now, 60_000, "a").is_ok());
        // Both windows full: the later reset wins; a tie names the minute.
        let (limiter, now) = clocked();
        for call in 0..58u64 { at(&limiter, &now, call * 1_000, "a").unwrap(); }
        at(&limiter, &now, 59_500, "a").unwrap();
        at(&limiter, &now, 59_600, "a").unwrap();
        assert_eq!(refused(at(&limiter, &now, 59_700, "a")).1, Some(LIMIT_PER_SECOND), "second reset 60,500 after minute reset 60,000");
        let (limiter, now) = clocked();
        for call in 0..58u64 { at(&limiter, &now, call * 1_000, "a").unwrap(); }
        at(&limiter, &now, 59_000, "a").unwrap();
        at(&limiter, &now, 59_000, "a").unwrap();
        assert_eq!(refused(at(&limiter, &now, 59_500, "a")).1, Some(LIMIT_PER_MINUTE), "both reset at 60,000");
        // Through command_credentials: not_permitted counts, the full token is never limited.
        let good = key("agent-1");
        let registry = SeatRegistry::with_seats(vec![SeatRecord { seat: "agent-1".into(), key_sha256: seat_key_sha256(&good), enabled: true, created_at_ms: 0 }]);
        let (limiter, now) = clocked();
        let mut admitted = None;
        let call = |command: &str, admitted: &mut Option<Admitted>| {
            let mut request = json!({"seat_key": good, "command": command});
            command_credentials(&mut request, Some("token"), &registry, &limiter, SEAT_ALLOWED_COMMANDS, admitted)
        };
        assert_eq!(call("jobs_list", &mut admitted).unwrap_err().code, "not_permitted");
        assert_eq!(admitted, None);
        assert_eq!(call("sourcebook.status", &mut admitted), Ok(true));
        assert_eq!(admitted, Some(Admitted { seat: "agent-1".into(), this_second: 0, this_minute: 58 }));
        assert_eq!(call("sourcebook.status", &mut None).unwrap_err().code, "too_many");
        for _ in 0..200 {
            let mut request = json!({"bridge_token": "token", "command": "jobs_list"});
            assert_eq!(command_credentials(&mut request, Some("token"), &registry, &limiter, &[], &mut None), Ok(false));
        }
        assert_eq!(limiter.calls_last_minute("agent-1"), 2);
        now.store(1_000, Ordering::SeqCst);
        assert_eq!(call("sourcebook.lookup", &mut None), Ok(true));
        // A poisoned log refuses every seat (fail closed).
        let (limiter, _now) = clocked();
        std::thread::scope(|scope| {
            let _ = scope.spawn(|| { let _log = limiter.inner.lock().unwrap(); panic!("poison the limiter"); }).join();
        });
        assert_eq!(limiter.admit("agent-1").unwrap_err().code, "seat_refused");
        assert_eq!((limiter.calls_last_minute("agent-1"), limiter.last_call_wall_ms("agent-1")), (0, None));
    }

    #[test]
    fn wp0366_too_many_refusal_shape() {
        let (limiter, now) = clocked();
        at(&limiter, &now, 0, "agent-1").unwrap();
        at(&limiter, &now, 0, "agent-1").unwrap();
        for (t, retry, seconds, limit, sentence) in [
            (1, 999, "1", LIMIT_PER_SECOND, "This seat may make 2 calls a second; wait retry_after_ms milliseconds, until reset_at_ms, then call again."),
        ] {
            let refusal = at(&limiter, &now, t, "agent-1").unwrap_err();
            assert_eq!((refusal.code, refusal.status, refusal.status_number()), ("too_many", "429 Too Many Requests", 429));
            let body: Value = serde_json::from_str(&refusal.body()).unwrap();
            let mut keys: Vec<&String> = body.as_object().unwrap().keys().collect();
            keys.sort();
            assert_eq!(keys, ["code", "error", "limit", "reset_at_ms", "retry_after_ms"]);
            assert_eq!(body, json!({"error": sentence, "code": "too_many", "limit": limit, "retry_after_ms": retry, "reset_at_ms": 1_000_000 + 1_000}));
            let reply = http_response(refusal.status, &refusal.body(), None);
            assert_eq!(header_value(&reply, "Retry-After"), Some(seconds));
            assert!(!reply.contains("agent-1"));
            let mut row = Value::Null;
            record_refusal_with(&mut RefusalCoalescer::default(), 0, &refusal, "POST", "/agent/command", |details| row = details);
            assert_eq!(row, json!({"code": "too_many", "status": 429, "method": "POST", "route": "/agent/command",
                "suppressed": 0, "retry_after_ms": retry, "limit": limit}));
            assert!(!row.to_string().contains("agent-1"));
        }
        let minute = Refusal::too_many(LIMIT_PER_MINUTE, 30_000, 5);
        assert_eq!(serde_json::from_str::<Value>(&minute.body()).unwrap()["error"],
            "This seat may make 60 calls a minute; wait retry_after_ms milliseconds, until reset_at_ms, then call again.");
        assert_eq!(retry_after_seconds(minute.status, &minute.body()), Some(30));
        assert_eq!(retry_after_seconds("429 Too Many Requests", &Refusal::too_many(LIMIT_PER_SECOND, 1_001, 0).body()), Some(2));
    }

    #[test]
    fn wp0366_allow_list() {
        assert_eq!(SEAT_ALLOWED_COMMANDS, ["sourcebook.status", "sourcebook.lookup", "sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.pictures.review", "sourcebook.run.status", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.calendar.resolve", "sourcebook.site.finding", "sourcebook.frames.list", "sourcebook.frames.evidence.list", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.resume", "sourcebook.job.file", "sourcebook.task.list", "sourcebook.task.save"]);
        for command in ["sourcebook.status", "sourcebook.lookup"] {
            assert_eq!(seat_may_run(command, SEAT_ALLOWED_COMMANDS), Ok(()));
        }
        for command in ["sourcebook.run.cancel", "sourcebook.operation.cancel", "operation.get", "sourcebook.depth.event",
            "jobs_list", "sourcebook.status ", "Sourcebook.status", "sourcebook.", "sourcebook.*", "sourcebook.lookup.x", ""] {
            assert_eq!(seat_may_run(command, SEAT_ALLOWED_COMMANDS).unwrap_err().code, "not_permitted", "{command}");
        }
        // A recording dispatcher sees the seat name as actor and never the key.
        let good = key("agent-1");
        let registry = SeatRegistry::with_seats(vec![SeatRecord { seat: "agent-1".into(), key_sha256: seat_key_sha256(&good), enabled: true, created_at_ms: 0 }]);
        let mut dispatched = Vec::new();
        for command in ["sourcebook.status", "sourcebook.lookup", "sourcebook.run.cancel"] {
            let mut request = json!({"seat_key": good, "operation_id": "op", "command": command, "input": {}});
            let mut admitted = None;
            if command_credentials(&mut request, None, &registry, &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut admitted).is_ok() {
                dispatched.push(request.clone());
            }
            assert!(request.get("seat_key").is_none(), "{command}: the key left the request at the credential step");
            assert!(!request.to_string().contains(SECRET));
        }
        assert_eq!(dispatched.len(), 2);
        // The key leaves the request first, also when the seat is refused.
        for supplied in [json!(key("agent-2")), json!(format!("vvseat1.agent-1.{}", "f".repeat(64))), json!(7)] {
            let mut request = json!({"seat_key": supplied, "command": "sourcebook.status"});
            let refusal = command_credentials(&mut request, None, &registry, &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut None).unwrap_err();
            assert_eq!(refusal.code, "seat_refused");
            assert!(request.get("seat_key").is_none());
        }
        for request in &dispatched {
            assert_eq!(request["actor_id"], "agent-1");
            assert!(!request.to_string().contains(SECRET) && !request.to_string().contains(&seat_key_sha256(&good)));
        }
    }

    #[test]
    fn wp0373_allow_list() {
        // Seat operations include only the caller’s own picture runs.
        assert_eq!(SEAT_ALLOWED_COMMANDS, ["sourcebook.status", "sourcebook.lookup", "sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.pictures.review", "sourcebook.run.status", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.calendar.resolve", "sourcebook.site.finding", "sourcebook.frames.list", "sourcebook.frames.evidence.list", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.resume", "sourcebook.job.file", "sourcebook.task.list", "sourcebook.task.save"]);
        let good = key("agent-1");
        let registry = SeatRegistry::with_seats(vec![SeatRecord { seat: "agent-1".into(), key_sha256: seat_key_sha256(&good), enabled: true, created_at_ms: 0 }]);
        for command in ["sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.pictures.review", "sourcebook.run.status", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.calendar.resolve", "sourcebook.site.finding", "sourcebook.frames.list", "sourcebook.frames.evidence.list", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.resume", "sourcebook.job.file", "sourcebook.task.list", "sourcebook.task.save"] {
            assert_eq!(seat_may_run(command, SEAT_ALLOWED_COMMANDS), Ok(()));
            // The seat's write and reads reach the dispatcher with the verified seat as actor and without the key.
            let mut request = json!({"seat_key": good, "operation_id": "op", "command": command, "input": {"subject_id": "s", "kind": "site", "link": "https://fan.example"}});
            let mut admitted = None;
            assert_eq!(command_credentials(&mut request, Some("token"), &registry, &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut admitted), Ok(true), "{command}");
            assert_eq!(request["actor_id"], "agent-1");
            assert!(request.get("seat_key").is_none() && admitted.is_some() && !request.to_string().contains(SECRET), "{command}");
            // A seat cannot act under another name.
            let mut other = json!({"seat_key": good, "actor_id": "operator", "command": command});
            assert_eq!(command_credentials(&mut other, Some("token"), &registry, &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut None).unwrap_err().code, "actor_mismatch");
        }
        // Every other Sourcebook write, and near names, stay refused for a seat.
        for command in ["sourcebook.source.link", "sourcebook.subject.retire", "sourcebook.calendar.event.confirm", "sourcebook.note.set", "sourcebook.fetch.start", "sourcebook.depth.check",
            "sourcebook.sources", "sourcebook.source.add ", "sourcebook.source.add.x", "sourcebook.sites.list.all", "sourcebook.site.finding.delete", "sourcebook.frames.list.all", "sourcebook.frames.extract ", "sourcebook.job.file ", "sourcebook.task.next.all", "sourcebook.subjects.list",
            "sourcebook.fetch.pause", "sourcebook.fetch.live", "sourcebook.fetch.state", "sourcebook.page", "sourcebook.page.read.all", "sourcebook.page.read ", "sourcebook.seat_day.reject"] {
            assert_eq!(seat_may_run(command, SEAT_ALLOWED_COMMANDS).unwrap_err().code, "not_permitted", "{command}");
        }
        // The operator's pause is refused for a seat at the credential step: nothing is dispatched.
        let mut pause = json!({"seat_key": good, "operation_id": "op", "command": "sourcebook.fetch.pause", "input": {"paused": true}});
        let refused = command_credentials(&mut pause, Some("token"), &registry, &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut None).unwrap_err();
        assert_eq!((refused.code, refused.status), ("not_permitted", "403 Forbidden"));
        assert!(pause.get("seat_key").is_none());
        // So is the read of the switch's state (the Options screen's; a seat sees `paused` in the capabilities).
        let mut state = json!({"seat_key": good, "command": "sourcebook.fetch.state", "input": {}});
        let refused = command_credentials(&mut state, Some("token"), &registry, &SeatLimiter::new(), SEAT_ALLOWED_COMMANDS, &mut None).unwrap_err();
        assert_eq!((refused.code, refused.status), ("not_permitted", "403 Forbidden"));
    }
}
