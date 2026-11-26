use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::Path, sync::{Arc, Mutex}, time::{Duration, Instant}};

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
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        Ok(Self {
            agent, port, authentication, nonce, writes: Arc::new(Mutex::new(())),
            youtube_date_index: Arc::default(), auto_retry_rebuilt: Arc::default(),
        })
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
        let send = |token: &str| self.agent.post(format!("http://127.0.0.1:{}/rpc", self.port))
            .header("Authorization", format!("Bearer {token}"))
            .header("Surreal-NS", "voxvulgi_trial")
            .header("Surreal-DB", "copy")
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .send(payload.as_slice());
        let token = self.authentication.token()?;
        let mut response = match send(&token) {
            // The server rejects this request at HTTP authentication, before dispatching SQL.
            Err(ureq::Error::StatusCode(401)) => match self.authentication.renew_rejected(&token)? {
                Some(replacement) => send(&replacement),
                None => Err(ureq::Error::StatusCode(401)),
            },
            response => response,
        }.map_err(|error| format!("SurrealDB request failed: {error}"))?;
        let body = response.body_mut().with_config().limit(max_bytes).read_to_vec()
            .map_err(|_| "Could not read the SurrealDB response")?;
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
}
