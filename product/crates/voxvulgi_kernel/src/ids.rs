//! Caller-made ids (VV-0356-TD-008, VV-0357-TD-004).

use crate::error::SbError;
use serde::{Deserialize, Serialize};
use std::fmt;

/// A library item id: `^[A-Za-z0-9_-]{1,128}$`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ItemId(String);

impl ItemId {
    pub const MAX_LEN: usize = 128;

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_valid(text: &str) -> bool {
        !text.is_empty()
            && text.len() <= Self::MAX_LEN
            && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }
}

impl TryFrom<&str> for ItemId {
    type Error = SbError;
    fn try_from(text: &str) -> Result<Self, SbError> {
        if ItemId::is_valid(text) {
            Ok(ItemId(text.to_owned()))
        } else {
            Err(SbError::invalid_input(
                "Use an item id of 1 to 128 letters, digits, '_' or '-'.",
            ))
        }
    }
}

impl TryFrom<String> for ItemId {
    type Error = SbError;
    fn try_from(text: String) -> Result<Self, SbError> {
        ItemId::try_from(text.as_str())
    }
}

impl From<ItemId> for String {
    fn from(id: ItemId) -> String {
        id.0
    }
}

impl fmt::Display for ItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// True for the hyphenated 8-4-4-4-12 hex form, any case.
fn is_uuid_shape(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// An operation id: a UUID, stored lowercase hyphenated. The client reuses it on retry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OperationId(String);

impl OperationId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for OperationId {
    type Error = SbError;
    fn try_from(text: &str) -> Result<Self, SbError> {
        let trimmed = text.trim();
        if is_uuid_shape(trimmed) {
            Ok(OperationId(trimmed.to_ascii_lowercase()))
        } else {
            Err(SbError::invalid_input(
                "Send operation_id as a UUID such as 0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4.",
            ))
        }
    }
}

impl TryFrom<String> for OperationId {
    type Error = SbError;
    fn try_from(text: String) -> Result<Self, SbError> {
        OperationId::try_from(text.as_str())
    }
}

impl From<OperationId> for String {
    fn from(id: OperationId) -> String {
        id.0
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A save id: a UUID v4 the host makes per save (the kernel has no random source).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SaveId(String);

impl SaveId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for SaveId {
    type Error = SbError;
    fn try_from(text: &str) -> Result<Self, SbError> {
        let lower = text.trim().to_ascii_lowercase();
        let b = lower.as_bytes();
        if is_uuid_shape(&lower) && b[14] == b'4' && matches!(b[19], b'8' | b'9' | b'a' | b'b') {
            Ok(SaveId(lower))
        } else {
            Err(SbError::invalid_input("A save id must be a UUID version 4."))
        }
    }
}

impl TryFrom<String> for SaveId {
    type Error = SbError;
    fn try_from(text: String) -> Result<Self, SbError> {
        SaveId::try_from(text.as_str())
    }
}

impl From<SaveId> for String {
    fn from(id: SaveId) -> String {
        id.0
    }
}

impl fmt::Display for SaveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    #[test]
    fn wp0359_item_id_pattern() {
        for ok in ["a", "Z9_-", "0123456789abcdef0123456789abcdef", &"x".repeat(128)] {
            assert_eq!(ItemId::try_from(ok).unwrap().as_str(), ok);
        }
        for bad in ["", " a", "a b", "a/b", "a.b", "é", &"x".repeat(129), "item:1"] {
            let err = ItemId::try_from(bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidInput, "{bad:?}");
        }
        let id = ItemId::try_from("abc").unwrap();
        assert_eq!(serde_json::to_value(&id).unwrap(), serde_json::json!("abc"));
        assert!(serde_json::from_value::<ItemId>(serde_json::json!("a b")).is_err());
    }

    #[test]
    fn wp0359_operation_id_lowercase_uuid() {
        let id = OperationId::try_from("0B7C9D2E-1F3A-4C5B-8D6E-7F8091A2B3C4").unwrap();
        assert_eq!(id.as_str(), "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4");
        for bad in ["", "0b7c9d2e1f3a4c5b8d6e7f8091a2b3c4", "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3cg", "{0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4}"] {
            assert_eq!(OperationId::try_from(bad).unwrap_err().code, ErrorCode::InvalidInput, "{bad:?}");
        }
        assert!(SaveId::try_from("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4").is_ok());
        assert!(SaveId::try_from("0b7c9d2e-1f3a-1c5b-8d6e-7f8091a2b3c4").is_err(), "version 1 refused");
        assert!(SaveId::try_from("0b7c9d2e-1f3a-4c5b-cd6e-7f8091a2b3c4").is_err(), "variant refused");
    }
}
