//! Typed Sourcebook errors. Every message is one plain sentence naming what to do.

use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidInput,
    NotFound,
    RevConflict,
    Busy,
    Cancelled,
    JournalUnavailable,
    JournalFailed,
    StoreSlow,
    StoreConflict,
    StoreRefused,
    StoreUnavailable,
    NotReady,
    NotPermitted,
    OperationReused,
    TooLarge,
    /// WP-0373: a day budget is used up (`retry_after_ms` is the time to its reset).
    TooMany,
}

impl ErrorCode {
    /// The wire name, e.g. `REV_CONFLICT`.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::InvalidInput => "INVALID_INPUT",
            ErrorCode::NotFound => "NOT_FOUND",
            ErrorCode::RevConflict => "REV_CONFLICT",
            ErrorCode::Busy => "BUSY",
            ErrorCode::Cancelled => "CANCELLED",
            ErrorCode::JournalUnavailable => "JOURNAL_UNAVAILABLE",
            ErrorCode::JournalFailed => "JOURNAL_FAILED",
            ErrorCode::StoreSlow => "STORE_SLOW",
            ErrorCode::StoreConflict => "STORE_CONFLICT",
            ErrorCode::StoreRefused => "STORE_REFUSED",
            ErrorCode::StoreUnavailable => "STORE_UNAVAILABLE",
            ErrorCode::NotReady => "NOT_READY",
            ErrorCode::NotPermitted => "NOT_PERMITTED",
            ErrorCode::OperationReused => "OPERATION_REUSED",
            ErrorCode::TooLarge => "TOO_LARGE",
            ErrorCode::TooMany => "TOO_MANY",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SbError {
    pub code: ErrorCode,
    /// One plain sentence naming what to do.
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl SbError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        SbError { code, message: message.into(), retry_after_ms: None }
    }

    pub fn with_retry_after(mut self, ms: u64) -> Self {
        self.retry_after_ms = Some(ms);
        self
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        SbError::new(ErrorCode::InvalidInput, message)
    }
}

impl fmt::Display for SbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for SbError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_error_serialises_screaming_snake_case() {
        let value = serde_json::to_value(SbError::new(ErrorCode::RevConflict, "Reload the note.")).unwrap();
        assert_eq!(value, serde_json::json!({"code": "REV_CONFLICT", "message": "Reload the note."}));
        let busy = serde_json::to_value(SbError::new(ErrorCode::Busy, "Try again.").with_retry_after(250)).unwrap();
        assert_eq!(busy["retry_after_ms"], 250);
        for code in [ErrorCode::JournalUnavailable, ErrorCode::OperationReused, ErrorCode::TooLarge, ErrorCode::NotPermitted, ErrorCode::TooMany] {
            assert_eq!(serde_json::to_value(code).unwrap(), serde_json::json!(code.as_str()));
        }
    }
}
