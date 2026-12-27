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
pub const READ_HOST_SQL: &str = "SELECT host, next_allowed_ms, wait_until_ms, wait_level, wait_reason, wait_status, day, pages, pictures, gap_ms, first_wait_ms, set_by, set_at_ms, slow_level, clean_requests, wait_class, pace_seq, level_changed_ms FROM type::record('sb_host', $key) WHERE host != NONE;";
/// WP-0372: `host` and `wait_reason` arrive guarded in `$text` and are stored through
/// `string::slice` (`voxvulgi_kernel::text_merge!`), so a host such as `localhost:8080` stays text.
pub const SAVE_HOST_SQL: &str = concat!("UPSERT type::record('sb_host', $key) CONTENT ", voxvulgi_kernel::text_merge!("$row", "$text"), " RETURN NONE;");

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
        let map = |name: &str| match &row[name] {
            Value::Null => Ok(BTreeMap::new()),
            value => serde_json::from_value(value.clone()).map_err(|e| format!("invalid {name}: {e}")),
        };
        Ok(Some(HostRecord {
            next_allowed_ms: int(row, "next_allowed_ms"),
            wait_until_ms: row["wait_until_ms"].as_i64(),
            wait_level: u8::try_from(int(row, "wait_level")).unwrap_or(u8::MAX),
            wait_reason: row["wait_reason"].as_str().map(str::to_string),
            wait_status: row["wait_status"].as_u64().and_then(|s| u16::try_from(s).ok()),
            day: int(row, "day"),
            counts,
            gap_ms: map("gap_ms")?,
            first_wait_ms: map("first_wait_ms")?,
            set_by: row["set_by"].as_str().map(str::to_owned),
            set_at_ms: row["set_at_ms"].as_i64(),
            slow_level: u8::try_from(int(row, "slow_level")).unwrap_or(u8::MAX),
            clean_requests: u32::try_from(int(row, "clean_requests")).unwrap_or(0),
            wait_class: row["wait_class"].as_str().map(str::to_owned),
            pace_seq: row["pace_seq"].as_u64().unwrap_or(0),
            level_changed_ms: row["level_changed_ms"].as_i64(),
        }))
    }

    fn save(&self, host: &str, record: &HostRecord) -> Result<(), String> {
        let count = |class: &str| record.counts.get(class).copied().unwrap_or(0);
        let row = json!({
            "host": host, "next_allowed_ms": record.next_allowed_ms, "wait_until_ms": record.wait_until_ms,
            "wait_level": record.wait_level, "wait_reason": record.wait_reason, "wait_status": record.wait_status,
            "gap_ms": record.gap_ms, "first_wait_ms": record.first_wait_ms, "set_at_ms": record.set_at_ms,
            "slow_level": record.slow_level, "clean_requests": record.clean_requests,
            "pace_seq": record.pace_seq, "level_changed_ms": record.level_changed_ms,
            "day": record.day, "pages": count(PAGE), "pictures": count(PICTURE), "updated_at_ms": self.clock.wall_ms(),
        });
        let mut row = row;
        let mut text = json!({
            "set_by": voxvulgi_kernel::text::opt_text(record.set_by.as_deref()),
            "wait_class": voxvulgi_kernel::text::opt_text(record.wait_class.as_deref()),
        });
        voxvulgi_kernel::text::split_text(&mut row, &mut text);
        self.store.commit(SAVE_HOST_SQL, json!({"key": host_record_key(host), "row": row, "text": text})).map(|_| ()).map_err(|e| format!("{e:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_pacing_gate::FakeClock;
    use std::sync::Mutex;
    use voxvulgi_kernel::StoreError;

    #[derive(Default)]
    struct Capture(Mutex<Vec<Value>>);
    impl StorePort for Capture {
        fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
            assert_eq!(sql, READ_HOST_SQL);
            let rows = self.0.lock().unwrap();
            let Some(saved) = rows.iter().rev().find(|r| r["key"] == params["key"]) else { return Ok(vec![json!([])]) };
            let mut row = saved["row"].clone();
            row.as_object_mut().unwrap().extend(voxvulgi_kernel::text::unguarded(&saved["text"]));
            Ok(vec![json!([row])])
        }
        fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
            assert_eq!(sql, SAVE_HOST_SQL);
            self.0.lock().unwrap().push(params);
            Ok(vec![])
        }
        fn define(&self, _: &[&str]) -> Result<(), StoreError> {
            Ok(())
        }
        fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
            work()
        }
    }

    #[test]
    fn wp0373_host_store_keeps_pace_fields() {
        let store = SbHostStore::new(Arc::new(Capture::default()), Arc::new(FakeClock::new(5)));
        host_pacing_gate::check_host_store(&store, "check.test", &[PAGE, PICTURE], &["slow_down", "blocked"]).unwrap();
    }

    #[test]
    fn wp0372_host_and_wait_reason_are_guarded() {
        let capture = Arc::new(Capture::default());
        let store = SbHostStore::new(capture.clone(), Arc::new(FakeClock::new(5)));
        let mut record = HostRecord { next_allowed_ms: 1, wait_until_ms: None, wait_level: 0, wait_reason: Some("2004-02-29".into()), wait_status: None, day: 2, counts: BTreeMap::new(), ..Default::default() };
        store.save("localhost:8080", &record).unwrap();
        record.wait_reason = None;
        store.save("a:b", &record).unwrap();
        let sent = capture.0.lock().unwrap().clone();
        assert_eq!((sent[0]["text"].clone(), sent[1]["text"].clone()), (json!({"host": "~localhost:8080", "wait_reason": "~2004-02-29", "set_by": null, "wait_class": null}), json!({"host": "~a:b", "wait_reason": null, "set_by": null, "wait_class": null})));
        assert!(sent.iter().all(|p| p["row"].get("host").is_none() && p["row"].get("wait_reason").is_none() && p["row"]["day"] == 2));
        assert!(SAVE_HOST_SQL.contains("object::extend($row, ") && SAVE_HOST_SQL.contains("object::entries($text ?? {})"));
    }
}
