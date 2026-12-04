//! Input helpers of the tag and album commands (moved from the host's collections.rs by the
//! WP-0361 split, VV-0361-TD-001).

use serde_json::Value;
use voxvulgi_annotations::TagKind;
use voxvulgi_kernel::{ErrorCode, SbError};

pub fn kind_of(input: &Value) -> Result<Option<TagKind>, SbError> {
    match input.get("kind") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone()).map(Some)
            .map_err(|_| SbError::invalid_input("Send kind as tag or album.")),
    }
}

pub fn ids_of(input: &Value, max: usize) -> Result<Vec<String>, SbError> {
    let list = input.get("item_ids").and_then(Value::as_array)
        .ok_or_else(|| SbError::invalid_input(format!("Send item_ids as a list of 1 to {max} item ids.")))?;
    let mut ids: Vec<String> = Vec::new();
    for value in list {
        let id = voxvulgi_kernel::ItemId::try_from(value.as_str().unwrap_or_default().trim())?.as_str().to_owned();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() || ids.len() > max {
        return Err(SbError::new(ErrorCode::TooLarge, format!("Send 1 to {max} item ids ({} were sent).", ids.len())));
    }
    Ok(ids)
}
