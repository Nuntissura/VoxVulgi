//! The pacing gate's configuration and its store (decision host-gate, VV-0367-TD-026): classes page and picture,
//! refusal waits, and `sb_host:<sha256 of the host key>` written with one UPSERT per change through `StorePort`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use host_pacing_gate::{ClassLimits, Clock, GateConfig, HostRecord, HostStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_kernel::StorePort;

pub const PAGE: &str = "page";
pub const PICTURE: &str = "picture";
pub const READ_HOST_SQL: &str = "SELECT host, next_allowed_ms, wait_until_ms, wait_level, wait_reason, wait_status, day, pages, pictures FROM type::record('sb_host', $key) WHERE host != NONE;";
pub const SAVE_HOST_SQL: &str = "UPSERT type::record('sb_host', $key) CONTENT $row RETURN NONE;";

/// interface.gates.classes and refusal_waits.
pub fn gate_config() -> GateConfig {
    let class = |ms: u64, cap: u32| ClassLimits { interval: Duration::from_millis(ms), jitter_pct: 25, daily_cap: cap };
    GateConfig {
        classes: vec![(PAGE.to_string(), class(2_000, 2_000)), (PICTURE.to_string(), class(1_000, 5_000))],
        refusal_first_wait: Duration::from_secs(3_600),
        refusal_max_wait: Duration::from_secs(86_400),
        site_wait_min: Duration::from_secs(1),
        site_wait_max: Duration::from_secs(7 * 86_400),
    }
}

/// The record key: lowercase hex SHA-256 of the host key.
pub fn host_record_key(host_key: &str) -> String {
    hex::encode(Sha256::digest(host_key.as_bytes()))
}

/// `HostStore` over the Sourcebook store port.
pub struct SbHostStore {
    store: Arc<dyn StorePort + Send + Sync>,
    clock: Arc<dyn Clock>,
}

impl SbHostStore {
    pub fn new(store: Arc<dyn StorePort + Send + Sync>, clock: Arc<dyn Clock>) -> SbHostStore {
        SbHostStore { store, clock }
    }
}

fn int(row: &Value, field: &str) -> i64 {
    row[field].as_i64().unwrap_or(0)
}

impl HostStore for SbHostStore {
    fn load(&self, host: &str) -> Result<Option<HostRecord>, String> {
        let results = self.store.read(READ_HOST_SQL, json!({"key": host_record_key(host)})).map_err(|e| format!("{e:?}"))?;
        let Some(row) = results.last().and_then(|rows| rows.as_array()).and_then(|rows| rows.first()) else {
            return Ok(None);
        };
        let mut counts = BTreeMap::new();
        counts.insert(PAGE.to_string(), u32::try_from(int(row, "pages")).unwrap_or(u32::MAX));
        counts.insert(PICTURE.to_string(), u32::try_from(int(row, "pictures")).unwrap_or(u32::MAX));
        Ok(Some(HostRecord {
            next_allowed_ms: int(row, "next_allowed_ms"),
            wait_until_ms: row["wait_until_ms"].as_i64(),
            wait_level: u8::try_from(int(row, "wait_level")).unwrap_or(u8::MAX),
            wait_reason: row["wait_reason"].as_str().map(str::to_string),
            wait_status: row["wait_status"].as_u64().and_then(|s| u16::try_from(s).ok()),
            day: int(row, "day"),
            counts,
        }))
    }

    fn save(&self, host: &str, record: &HostRecord) -> Result<(), String> {
        let count = |class: &str| record.counts.get(class).copied().unwrap_or(0);
        let row = json!({
            "host": host, "next_allowed_ms": record.next_allowed_ms, "wait_until_ms": record.wait_until_ms,
            "wait_level": record.wait_level, "wait_reason": record.wait_reason, "wait_status": record.wait_status,
            "day": record.day, "pages": count(PAGE), "pictures": count(PICTURE), "updated_at_ms": self.clock.wall_ms(),
        });
        self.store.commit(SAVE_HOST_SQL, json!({"key": host_record_key(host), "row": row})).map(|_| ()).map_err(|e| format!("{e:?}"))
    }
}
