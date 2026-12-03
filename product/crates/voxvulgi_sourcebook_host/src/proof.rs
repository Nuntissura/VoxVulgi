//! `sourcebook.proof.hold_lock` (decision proof-hold-lock): on the isolated `--agent-headless`
//! profile only, a thread holds the save gate (as a save would) or the engine write lock for up
//! to 60 s, so the hidden-app proof can show the window stays live. Every call writes a trace row.

use std::time::Duration;

use serde_json::{json, Value};
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, SbError, StorePort};

use crate::{Host, ProfileKind};

pub(crate) const MAX_HOLD_MS: u64 = 60_000;

pub(crate) fn hold_lock(host: &Host, input: &Value) -> Result<Value, SbError> {
    if host.profile != ProfileKind::Headless {
        return Err(SbError::new(ErrorCode::NotPermitted, "This proof command runs only on an isolated --agent-headless profile."));
    }
    let lock = input.get("lock").and_then(Value::as_str).unwrap_or_default().to_owned();
    if lock != "save" && lock != "engine_write" {
        return Err(SbError::invalid_input("Send lock as \"save\" or \"engine_write\"."));
    }
    let ms = input.get("ms").and_then(Value::as_u64).filter(|ms| (1..=MAX_HOLD_MS).contains(ms))
        .ok_or_else(|| SbError::invalid_input("Send ms from 1 to 60000."))?;
    host.emit("sourcebook_proof_hold", json!({"lock": lock, "ms": ms}), "info");
    let gate = host.gate;
    let store = std::sync::Arc::clone(&host.store);
    let trace = std::sync::Arc::clone(&host.trace);
    let held_until_ms = now_ms() + ms as i64;
    std::thread::Builder::new().name("vv-sourcebook-proof-hold".into()).spawn(move || {
        let hold = Duration::from_millis(ms);
        let outcome = if lock == "save" {
            match gate.enter(&CancelFlag::new(), Duration::from_secs(60)) {
                Ok(_guard) => { std::thread::sleep(hold); Ok(()) }
                Err(error) => Err(error.message),
            }
        } else {
            let port: &dyn StorePort = store.as_ref();
            port.with_engine_write_lock(&mut || { std::thread::sleep(hold); Ok(()) }).map_err(|e| format!("{e:?}"))
        };
        trace("sourcebook_proof_hold", json!({"lock": lock, "ms": ms, "released": outcome.is_ok(), "error": outcome.err()}), "info");
    }).map_err(|error| SbError::new(ErrorCode::StoreUnavailable, format!("The proof hold could not start ({error}).")))?;
    Ok(json!({"held_until_ms": held_until_ms}))
}
