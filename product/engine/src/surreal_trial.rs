use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex}, time::{Duration, Instant}};

/// How long one request may wait for the store. Schema, migration verification and index steps
/// of a start may wait minutes on a slow disk; any other request is answered within a minute or
/// reported as slow storage. Both stay bounded.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const STARTUP_REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
/// Tries of a request that only reads, so a retry changes nothing; a write is sent once.
const READ_TRIES: u32 = 2;
const STARTUP_READ_TRIES: u32 = 3;

struct InFlight {
    id: u64,
    label: String,
    started: Instant,
}

static IN_FLIGHT: Mutex<Vec<InFlight>> = Mutex::new(Vec::new());
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// The request to the store that has waited longest now: its statement and phase, and how long.
pub fn slowest_request() -> Option<(String, Duration)> {
    let in_flight = IN_FLIGHT.lock().ok()?;
    in_flight.iter().min_by_key(|request| request.started)
        .map(|request| (request.label.clone(), request.started.elapsed()))
}

struct InFlightGuard(u64);

impl InFlightGuard {
    fn begin(label: &str) -> Self {
        let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut in_flight) = IN_FLIGHT.lock() {
            in_flight.push(InFlight { id, label: label.to_owned(), started: Instant::now() });
        }
        Self(id)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut in_flight) = IN_FLIGHT.lock() {
            in_flight.retain(|request| request.id != self.0);
        }
    }
}

/// While it lives, requests of this store (and its clones) belong to a step of a start: they may
/// wait longer and their errors name the step.
pub struct StartupPhase {
    phase: Arc<Mutex<Option<&'static str>>>,
    previous: Option<&'static str>,
}

impl Drop for StartupPhase {
    fn drop(&mut self) {
        if let Ok(mut phase) = self.phase.lock() {
            *phase = self.previous;
        }
    }
}

/// The first statement of a request, short: which request it was, without any parameter value.
fn statement_label(sql: &str) -> String {
    let text = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    // WP-0372: skip the shared `LET $vv_*` text helpers (`surreal_store_text::with_text`).
    let first = text.split(';').map(str::trim)
        .find(|s| !s.is_empty() && *s != "BEGIN TRANSACTION" && !s.starts_with("LET $vv_"))
        .unwrap_or_default();
    let mut label: String = first.chars().take(90).collect();
    if first.chars().count() > 90 { label.push('…'); }
    label
}

/// Whether a request only reads: no statement writes, defines or calls a function of the profile.
fn only_reads(sql: &str) -> bool {
    let upper = sql.to_ascii_uppercase();
    !upper.contains("FN::") && !upper
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| matches!(word, "CREATE" | "UPDATE" | "UPSERT" | "DELETE" | "INSERT" | "RELATE" | "DEFINE"
            | "REMOVE" | "REBUILD" | "ALTER" | "KILL" | "LIVE" | "BEGIN" | "COMMIT"))
}

#[derive(Deserialize)]
struct Endpoint {
    port: u16,
    token: String,
    nonce: String,
}

#[derive(Clone)]
enum Authentication {
    Fixed(Arc<str>),
    #[cfg(windows)]
    Owned(Arc<crate::surreal_desktop_runtime::OwnedAuthentication>),
}

impl Authentication {
    fn token(&self) -> Result<Arc<str>, String> {
        match self {
            Self::Fixed(token) => Ok(token.clone()),
            #[cfg(windows)]
            Self::Owned(auth) => auth.token(),
        }
    }

    fn renew_rejected(&self, _rejected: &str) -> Result<Option<Arc<str>>, String> {
        match self {
            Self::Fixed(_) => Ok(None),
            #[cfg(windows)]
            Self::Owned(auth) => auth.renew_rejected(_rejected).map(Some),
        }
    }
}

#[derive(Debug, Deserialize, serde::Serialize)]
pub struct VerifiedMigration {
    pub source_sha256: String,
    pub user_version: u64,
    pub table_count: u64,
    pub row_count: u64,
}

#[derive(Deserialize)]
struct MigrationRecord {
    format_version: u64,
    status: String,
    exact_verified: bool,
    #[serde(flatten)]
    receipt: VerifiedMigration,
}

#[derive(Default)]
struct YoutubeDateIndexReadiness {
    ready: bool,
    last_checked: Option<Instant>,
}

#[derive(Clone)]
pub struct SurrealTrial {
    agent: ureq::Agent,
    port: u16,
    authentication: Authentication,
    nonce: String,
    pub(crate) writes: Arc<Mutex<()>>,
    youtube_date_index: Arc<Mutex<YoutubeDateIndexReadiness>>,
    /// The retry indexes this connection had built again, so a second preparation leaves that build be.
    pub(crate) auto_retry_rebuilt: Arc<Mutex<Vec<&'static str>>>,
    /// The step of a start this store is in, if any.
    startup_phase: Arc<Mutex<Option<&'static str>>>,
}

impl SurrealTrial {
    pub fn connect(profile: &Path) -> Result<Self, String> {
        if !profile.is_absolute() || profile.join("db/app.sqlite").exists() {
            return Err("Use a disposable trial directory without a SQLite database".into());
        }
        let marker = profile.join("surreal_trial_endpoint.json");
        let contents = fs::read(&marker).map_err(|_| "Missing disposable SurrealDB endpoint")?;
        let endpoint: Endpoint =
            serde_json::from_slice(&contents).map_err(|_| "Invalid disposable SurrealDB endpoint")?;
        Self::connect_authenticated(endpoint.port, endpoint.token, endpoint.nonce)
    }

    pub(crate) fn connect_authenticated(port: u16, token: String, nonce: String) -> Result<Self, String> {
        Self::connect_with_auth(port, Authentication::Fixed(Arc::from(token)), nonce)
    }

    #[cfg(windows)]
    pub(crate) fn connect_owned(
        authentication: Arc<crate::surreal_desktop_runtime::OwnedAuthentication>, nonce: String,
    ) -> Result<Self, String> {
        Self::connect_with_auth(authentication.port(), Authentication::Owned(authentication), nonce)
    }

    /// Connects to an owned store whose profile identity is not stored yet. Only the native
    /// bootstrap may use this; it writes the identity and then calls `require_profile_identity`.
    #[cfg(windows)]
    pub(crate) fn connect_owned_for_bootstrap(
        authentication: Arc<crate::surreal_desktop_runtime::OwnedAuthentication>, nonce: String,
    ) -> Result<Self, String> {
        Self::unverified(authentication.port(), Authentication::Owned(authentication), nonce)
    }

    /// A store test's own in-memory server, before its profile identity exists.
    #[cfg(test)]
    pub(crate) fn connect_for_store_test(port: u16, token: String, nonce: String) -> Result<Self, String> {
        Self::unverified(port, Authentication::Fixed(Arc::from(token)), nonce)
    }

    fn connect_with_auth(port: u16, authentication: Authentication, nonce: String) -> Result<Self, String> {
        let trial = Self::unverified(port, authentication, nonce)?;
        trial.require_profile_identity()?;
        Ok(trial)
    }

    pub(crate) fn require_profile_identity(&self) -> Result<(), String> {
        let proof = self.query("SELECT VALUE nonce FROM ONLY trial_profile:owner", json!({}))?;
        if proof.as_slice() != [json!(&self.nonce)] {
            return Err("SurrealDB profile identity does not match".into());
        }
        Ok(())
    }

    fn unverified(port: u16, authentication: Authentication, nonce: String) -> Result<Self, String> {
        if port == 0 || authentication.token()?.is_empty() || nonce.len() != 32
            || !nonce.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Invalid disposable SurrealDB endpoint".into());
        }
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build()
            .into();
        Ok(Self {
            agent, port, authentication, nonce, writes: Arc::new(Mutex::new(())),
            youtube_date_index: Arc::default(), auto_retry_rebuilt: Arc::default(), startup_phase: Arc::default(),
        })
    }

    /// Marks the requests of this store, until the returned value is dropped, as a step of a start.
    pub fn startup_phase(&self, name: &'static str) -> StartupPhase {
        let previous = self.startup_phase.lock().ok().and_then(|mut phase| phase.replace(name));
        StartupPhase { phase: Arc::clone(&self.startup_phase), previous }
    }

    /// The same store reached through another port, as a new connection would see it.
    #[cfg(test)]
    pub(crate) fn through_port_for_test(&self, port: u16) -> Self {
        Self { port, auto_retry_rebuilt: Arc::default(), startup_phase: Arc::default(), ..self.clone() }
    }

    #[cfg(test)]
    pub(crate) fn port_for_test(&self) -> u16 {
        self.port
    }

    pub(crate) fn profile_nonce(&self) -> &str {
        &self.nonce
    }

    pub(crate) fn trial_youtube_publication_cache_ready(&self) -> Result<bool, String> {
        let Ok(mut status) = self.youtube_date_index.try_lock() else { return Ok(false); };
        if status.ready {
            return Ok(true);
        }
        if status.last_checked.is_some_and(|checked| checked.elapsed() < Duration::from_secs(5)) {
            return Ok(false);
        }
        status.last_checked = Some(Instant::now());
        let results = self.query(
            "INFO FOR INDEX idx_vv_provider_metadata_observation_source ON media_provider_metadata_observation;",
            json!({}),
        )?;
        status.ready = results.first().is_some_and(|row| row["building"]["status"] == "ready");
        if results.first().is_some_and(|row| row["building"]["status"] == "error") {
            return Err("The copied YouTube publication-date index failed to build".into());
        }
        Ok(status.ready)
    }

    pub fn verified_migration(&self) -> Result<VerifiedMigration, String> {
        let mut rows = self.query("SELECT * FROM ONLY vv_migration:full", json!({}))?;
        let record: MigrationRecord = serde_json::from_value(
            rows.pop().ok_or("Missing SurrealDB migration verification")?,
        )
        .map_err(|_| "SurrealDB migration has no complete verification record")?;
        let receipt = record.receipt;
        if record.format_version != 1
            || record.status != "complete"
            || !record.exact_verified
            || receipt.source_sha256.len() != 64
            || !receipt.source_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            || receipt.user_version == 0
            || receipt.table_count == 0
            || receipt.row_count == 0
        {
            return Err("SurrealDB migration verification is incomplete".into());
        }
        Ok(receipt)
    }

    pub(crate) fn query(&self, sql: &str, params: Value) -> Result<Vec<Value>, String> {
        self.query_with_response_limit(sql, params, 32 * 1024 * 1024)
    }

    pub(crate) fn query_with_response_limit(
        &self, sql: &str, params: Value, max_bytes: u64,
    ) -> Result<Vec<Value>, String> {
        let payload = serde_json::to_vec(&json!({"id": 1, "method": "query", "params": [sql, params]}))
            .map_err(|_| "Could not encode the SurrealDB request")?;
        let phase = self.startup_phase.lock().ok().and_then(|phase| *phase);
        let (timeout, tries) = if phase.is_some() { (STARTUP_REQUEST_TIMEOUT, STARTUP_READ_TRIES) } else { (REQUEST_TIMEOUT, READ_TRIES) };
        let tries = if only_reads(sql) { tries } else { 1 };
        let label = match phase {
            Some(phase) => format!("{} during {phase}", statement_label(sql)),
            None => statement_label(sql),
        };
        let mut attempt = 0;
        let mut response = loop {
            attempt += 1;
            let _in_flight = InFlightGuard::begin(&label);
            match self.send_query(&payload, timeout) {
                Ok(response) => break response,
                // A read changes nothing, so it is asked again after a pause; a write never is.
                Err(ureq::Error::Timeout(_) | ureq::Error::Io(_) | ureq::Error::ConnectionFailed) if attempt < tries => {
                    std::thread::sleep(Duration::from_secs(2_u64.pow(attempt)));
                }
                Err(ureq::Error::Timeout(_)) => return Err(format!(
                    "SurrealDB request failed ({label}): storage is slow: no answer within {} s", timeout.as_secs())),
                Err(error) => return Err(format!("SurrealDB request failed ({label}): {error}")),
            }
        };
        let body = response.body_mut().with_config().limit(max_bytes).read_to_vec()
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => format!("SurrealDB request failed ({label}): storage is slow: the answer did not arrive within {} s", timeout.as_secs()),
                _ => "Could not read the SurrealDB response".to_owned(),
            })?;
        let mut reply: Value = serde_json::from_slice(&body)
            .map_err(|_| "Invalid SurrealDB response")?;
        let statements = reply.get_mut("result").and_then(Value::as_array_mut)
            .ok_or("SurrealDB refused the request")?;
        if let Some(failed) = statements.iter().rev().find(|s| s["status"] != "OK") {
            let reason = failed["result"].as_str().unwrap_or("");
            #[cfg(test)]
            for refused in statements.iter().filter(|s| s["status"] != "OK") {
                eprintln!("SurrealDB refused a statement: {}", refused["result"]);
            }
            if reason.contains("Transaction conflict") {
                return Err("SurrealDB transaction conflicted".into());
            }
            return Err("SurrealDB statement failed".into());
        }
        Ok(statements.iter_mut().map(|statement| statement["result"].take()).collect())
    }

    fn send_query(&self, payload: &[u8], timeout: Duration) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        let send = |token: &str| self.agent.post(format!("http://127.0.0.1:{}/rpc", self.port))
            .config().timeout_global(Some(timeout)).build()
            .header("Authorization", format!("Bearer {token}"))
            .header("Surreal-NS", "voxvulgi_trial")
            .header("Surreal-DB", "copy")
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .send(payload);
        let token = self.authentication.token().map_err(|error| ureq::Error::Io(std::io::Error::other(error)))?;
        match send(&token) {
            // The server rejects this request at HTTP authentication, before dispatching SQL.
            Err(ureq::Error::StatusCode(401)) => match self.authentication.renew_rejected(&token)
                .map_err(|error| ureq::Error::Io(std::io::Error::other(error)))? {
                Some(replacement) => send(&replacement),
                None => Err(ureq::Error::StatusCode(401)),
            },
            response => response,
        }
    }
}

#[cfg(test)]
mod wp0372_label_tests {
    use super::statement_label;

    #[test]
    fn wp0372_label_skips_the_text_helpers() {
        let sql = crate::surreal_store_text::with_text("BEGIN TRANSACTION; UPDATE job SET error = $vv_text($error); COMMIT TRANSACTION;");
        assert_eq!(statement_label(&sql), "UPDATE job SET error = $vv_text($error)");
        assert_eq!(statement_label("BEGIN TRANSACTION; SELECT * FROM job; COMMIT TRANSACTION;"), "SELECT * FROM job");
        assert_eq!(statement_label("LET $x = 1; RETURN $x;"), "LET $x = 1");
    }
}
