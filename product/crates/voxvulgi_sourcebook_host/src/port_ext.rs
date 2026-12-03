//! Small helpers over `StorePort`: typed reads, row lists and the engine-error bridge.

use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use voxvulgi_kernel::{ErrorCode, SbError, StoreError, StorePort};

/// Statement `index` of a read, decoded.
pub(crate) fn read_at<T: DeserializeOwned>(port: &dyn StorePort, sql: &str, params: Value, index: usize) -> Result<T, SbError> {
    let mut results = port.read(sql, params)?;
    let value = results.get_mut(index).map(Value::take).ok_or_else(|| decode("a statement result is missing"))?;
    serde_json::from_value(value).map_err(|error| decode(&error.to_string()))
}

/// The last statement of a read, decoded.
pub(crate) fn read_last<T: DeserializeOwned>(port: &dyn StorePort, sql: &str, params: Value) -> Result<T, SbError> {
    let mut results = port.read(sql, params)?;
    let value = results.pop().ok_or_else(|| decode("no statement result"))?;
    serde_json::from_value(value).map_err(|error| decode(&error.to_string()))
}

pub(crate) fn decode(why: &str) -> SbError {
    SbError::from(StoreError::Decode(why.to_owned()))
}

/// An engine call's error text as a typed store error.
pub(crate) fn engine_error(error: String) -> SbError {
    SbError::from(voxvulgi_engine::sourcebook_port::map_engine_error(error))
}

pub(crate) fn not_found(item_id: &str) -> SbError {
    SbError::new(ErrorCode::NotFound, format!("No library item {item_id} exists; reload the gallery."))
}

/// Text of a JSON field, trimmed; `None` when absent or not a string.
pub(crate) fn text<'a>(input: &'a Value, field: &str) -> Option<&'a str> {
    input.get(field).and_then(Value::as_str).map(str::trim)
}

/// A row count: `SELECT count() ... GROUP ALL` answers `[{count}]` or `[]`.
pub(crate) fn count_of(port: &dyn StorePort, sql: &str, params: Value) -> Result<u64, SbError> {
    let rows: Vec<Value> = read_last(port, sql, params)?;
    Ok(rows.first().and_then(|row| row["count"].as_u64()).unwrap_or(0))
}

pub(crate) fn no_params() -> Value {
    json!({})
}
