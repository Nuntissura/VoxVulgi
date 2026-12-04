//! Small helpers over `StorePort`: the engine-error bridge and input text; the typed reads moved
//! to `voxvulgi_kernel::store_ext` (WP-0360, VV-0360-TD-003) and are re-exported here, so host
//! call sites do not change.

use serde_json::Value;
use voxvulgi_kernel::{ErrorCode, SbError};

pub(crate) use voxvulgi_kernel::store_ext::{count_of, decode, no_params, read_at, read_last};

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
