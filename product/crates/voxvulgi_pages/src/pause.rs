//! `sourcebook.fetch.pause` and `sourcebook.fetch.state` (VV-0373-POLICY-018, VV-0373-TD-014): the
//! operator's switch that stops every Sourcebook request at once, and its state for the Options
//! screen. The switch is one row in `sb_meta` (`voxvulgi_kernel::fetch::PAUSE_KEY`), not journaled;
//! the fetch client reads it before every request and before a fetch starts, and
//! `sourcebook.page.read` reads it before it asks the client (a page in the cache still answers).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_budget::Caller;
use voxvulgi_kernel::fetch::{fetch_paused, PAUSE_KEY, PAUSE_READ_SQL};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::text::text;
use voxvulgi_kernel::{ErrorCode, SbError, StorePort};

use crate::Asker;

pub const BAD_PAUSED: &str = "Send paused as true or false.";
pub const OPERATOR_ONLY: &str = "Only the operator pauses Sourcebook fetching.";
pub const OPERATOR_READS: &str = "Only the operator reads the Sourcebook fetch switch.";

/// The switch's row, with who set it last.
pub const PAUSE_WRITE_SQL: &str = concat!("UPSERT type::record('sb_meta', $key) MERGE ", voxvulgi_kernel::text_merge!("$fields", "$text"), " RETURN NONE;");

pub fn fetch_live(port: &dyn StorePort, asker: &Asker<'_>, input: &Value, now_ms: i64) -> Result<Value, SbError> {
    if !asker.window {
        return Err(SbError::new(ErrorCode::NotPermitted, "Change live access in Options."));
    }
    let enabled = input["enabled"].as_bool().ok_or_else(|| SbError::invalid_input("Choose whether to enable live access."))?;
    let fields = json!({"kind": "fetch_live", "enabled": enabled, "updated_at_ms": now_ms});
    port.commit(PAUSE_WRITE_SQL, json!({"key": voxvulgi_kernel::fetch::LIVE_KEY, "fields": fields, "text": {"actor": text("operator")}}))?;
    Ok(json!({"enabled": enabled}))
}

/// Explicit installed launch, before the window and bridge can change any settings.
/// Create only. An earlier operator refusal, including one racing the write, always wins.
pub fn prepare_public_job(port: &dyn StorePort, provision: impl FnOnce() -> Result<(), SbError>) -> Result<(), SbError> {
    use voxvulgi_kernel::fetch::{LIVE_KEY, PAUSED};
    if fetch_paused(port)? {
        return Err(SbError::new(ErrorCode::NotPermitted, PAUSED));
    }
    let rows: Vec<Value> = read_at(port, "SELECT enabled FROM type::record('sb_meta', $key);", json!({"key": LIVE_KEY}), 0)?;
    match rows.as_slice() {
        [] => {}
        [row] if row["enabled"] == true => return provision(),
        _ => return Err(SbError::new(ErrorCode::NotPermitted, "Live access was disabled. Enable it in Options.")),
    }
    provision()?;
    port.commit("CREATE type::record('sb_meta', $key) SET kind = 'fetch_live', enabled = true, actor = 'public_job', updated_at_ms = $now RETURN NONE;",
        json!({"key": LIVE_KEY, "now": voxvulgi_kernel::now_ms()}))?;
    Ok(())
}

/// How long the flag a process keeps is answered without asking the store.
pub const SEEN_FOR: Duration = Duration::from_secs(2);

/// The pause flag as this process last saw it, for a caller that asks often (the capabilities of
/// the bridge): set by `sourcebook.fetch.pause` in this process, else read from the store at most
/// every [`SEEN_FOR`]. The fetch client does not use it: it reads the store before every request.
#[derive(Debug, Default)]
pub struct PauseSeen(Mutex<Option<(bool, Instant)>>);

impl PauseSeen {
    /// The flag (None: never seen and the store did not answer). No lock is held while the store is read.
    pub fn get(&self, port: &dyn StorePort) -> Option<bool> {
        self.get_or_read(|| fetch_paused(port).ok())
    }

    fn get_or_read(&self, read: impl FnOnce() -> Option<bool>) -> Option<bool> {
        let seen = *self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((paused, _)) = seen.filter(|(_, at)| at.elapsed() < SEEN_FOR) {
            return Some(paused);
        }
        let fetched = read();
        let mut current = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if *current != seen {
            return current.map(|(paused, _)| paused);
        }
        let paused = fetched?;
        *current = Some((paused, Instant::now()));
        Some(paused)
    }

    pub fn set(&self, paused: bool) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some((paused, Instant::now()));
    }
}

#[test]
fn wp0373_slow_read_cannot_undo_a_new_pause() {
    let seen = PauseSeen::default();
    assert_eq!(seen.get_or_read(|| {
        seen.set(true);
        Some(false)
    }), Some(true));
    assert_eq!(seen.get_or_read(|| panic!("pause should be cached")), Some(true));
}

/// `sourcebook.fetch.pause {paused}`: from the operator's own window (recorded as `operator`) or
/// with the full bridge key (recorded under the name it declared, not verified); a verified seat
/// is refused (the command is also off the seat list).
pub fn fetch_pause(port: &dyn StorePort, asker: &Asker<'_>, input: &Value, now_ms: i64, seen: Option<&PauseSeen>) -> Result<Value, SbError> {
    let paused = input.get("paused").and_then(Value::as_bool).ok_or_else(|| SbError::invalid_input(BAD_PAUSED))?;
    if !asker.window && asker.verified {
        return Err(SbError::new(ErrorCode::NotPermitted, OPERATOR_ONLY));
    }
    let caller = Caller::of(asker.actor, asker.verified, asker.window)?;
    let fields = json!({"kind": "fetch_pause", "paused": paused, "verified": caller.verified, "updated_at_ms": now_ms});
    port.commit(PAUSE_WRITE_SQL, json!({"key": PAUSE_KEY, "fields": fields, "text": {"actor": text(&caller.added_by)}}))?;
    if let Some(seen) = seen {
        seen.set(paused);
    }
    Ok(json!({ "paused": paused }))
}

/// `sourcebook.fetch.state {}`: `{paused, actor, verified, updated_at_ms}` of the switch (never
/// set: not paused, the rest null). For the window and the full bridge key; a verified seat is
/// refused (a seat sees `sourcebook_fetch.paused` in the capabilities).
pub fn fetch_state(port: &dyn StorePort, asker: &Asker<'_>) -> Result<Value, SbError> {
    if !asker.window && asker.verified {
        return Err(SbError::new(ErrorCode::NotPermitted, OPERATOR_READS));
    }
    let row = read_at::<Vec<Value>>(port, PAUSE_READ_SQL, json!({ "key": PAUSE_KEY }), 0)?.into_iter().next().unwrap_or(Value::Null);
    Ok(json!({"paused": row["paused"] == true, "actor": row["actor"].as_str(), "verified": row["verified"].as_bool(), "updated_at_ms": row["updated_at_ms"].as_i64()}))
}
