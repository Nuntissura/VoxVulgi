//! The journal line: RFC 8785 bytes of the line object plus `\n`, chained by `prev`.

use crate::JournalError;
use handshake_canonical_json::{jcs_bytes, jcs_from_slice};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use voxvulgi_kernel::{EntryDraft, EntryKind, MAX_EXACT_INTEGER};

/// A line (without its `\n`) is at most this many bytes.
pub const MAX_LINE_BYTES: usize = 262_144;
/// `prev` of the first line (seq 1).
pub const ZERO_PREV: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub v: u32,
    pub seq: u64,
    pub prev: String,
    pub at_ms: i64,
    pub save_id: String,
    pub op_id: Option<String>,
    pub actor: String,
    pub actor_verified: bool,
    pub kind: EntryKind,
    pub key: Map<String, Value>,
    pub field: String,
    pub rev: u64,
    pub after: Value,
}

/// Lowercase hex SHA-256 of a line's bytes without its `\n`.
pub fn line_sha256(bytes: &[u8]) -> String {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    hex::encode(Sha256::digest(body))
}

fn is_hex64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn integers_exact(value: &Value) -> bool {
    match value {
        Value::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(u), _) => u <= MAX_EXACT_INTEGER,
            (None, Some(i)) => i.unsigned_abs() <= MAX_EXACT_INTEGER,
            _ => true,
        },
        Value::Array(items) => items.iter().all(integers_exact),
        Value::Object(map) => map.values().all(integers_exact),
        _ => true,
    }
}

fn corrupt(reason: impl Into<String>) -> JournalError {
    JournalError::Corrupt { segment: String::new(), line: 0, reason: reason.into() }
}

/// Encode one line: `jcs_bytes` of the line object, then `\n`. Refuses integers above
/// 9,007,199,254,740,991 and lines over [`MAX_LINE_BYTES`]; the result always decodes.
pub fn encode_line(seq: u64, prev: &str, draft: &EntryDraft) -> Result<Vec<u8>, JournalError> {
    if seq == 0 {
        return Err(JournalError::WriteFailed("sequence numbers start at 1".into()));
    }
    if !is_hex64(prev) {
        return Err(JournalError::WriteFailed("prev must be 64 lowercase hex characters".into()));
    }
    let line = Line {
        v: 1,
        seq,
        prev: prev.to_owned(),
        at_ms: draft.at_ms,
        save_id: draft.save_id.clone(),
        op_id: draft.op_id.clone(),
        actor: draft.actor.clone(),
        actor_verified: draft.actor_verified,
        kind: draft.kind,
        key: draft.key.clone(),
        field: draft.field.clone(),
        rev: draft.rev,
        after: draft.after.clone(),
    };
    if seq > MAX_EXACT_INTEGER
        || line.rev > MAX_EXACT_INTEGER
        || line.at_ms.unsigned_abs() > MAX_EXACT_INTEGER
        || !integers_exact(&Value::Object(line.key.clone()))
        || !integers_exact(&line.after)
    {
        return Err(JournalError::IntegerTooLarge);
    }
    let mut bytes = jcs_bytes(&line).map_err(|e| JournalError::WriteFailed(format!("canonical JSON: {e}")))?;
    if bytes.len() > MAX_LINE_BYTES {
        return Err(JournalError::TooLarge { bytes: bytes.len() });
    }
    decode_line(&bytes)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// RFC 8785 bytes of any JSON value through the shared asset (`jcs_bytes`), for files other than
/// journal lines (the `vv` facts file). Refuses integers above 9,007,199,254,740,991.
pub fn encode_canonical(value: &Value) -> Result<Vec<u8>, JournalError> {
    if !integers_exact(value) {
        return Err(JournalError::IntegerTooLarge);
    }
    jcs_bytes(value).map_err(|e| JournalError::WriteFailed(format!("canonical JSON: {e}")))
}

/// Decode one line (with or without its `\n`). Refuses bytes that are not exactly their own
/// `jcs_from_slice` form (non-canonical order, spacing or numbers), duplicate keys, unknown fields,
/// lines over [`MAX_LINE_BYTES`] and integers above 9,007,199,254,740,991.
pub fn decode_line(bytes: &[u8]) -> Result<Line, JournalError> {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    if body.len() > MAX_LINE_BYTES {
        return Err(JournalError::TooLarge { bytes: body.len() });
    }
    let canonical = jcs_from_slice(body, MAX_LINE_BYTES).map_err(|e| corrupt(format!("not one JSON value with unique keys: {e}")))?;
    let value: Value = serde_json::from_slice(body).map_err(|e| corrupt(format!("not JSON: {e}")))?;
    if !integers_exact(&value) {
        return Err(JournalError::IntegerTooLarge);
    }
    if canonical != body {
        return Err(corrupt("not in RFC 8785 canonical form"));
    }
    let line: Line = serde_json::from_value(value).map_err(|e| corrupt(format!("not a journal line: {e}")))?;
    if line.v != 1 {
        return Err(corrupt(format!("unknown line version {}", line.v)));
    }
    if line.seq == 0 || !is_hex64(&line.prev) {
        return Err(corrupt("bad seq or prev"));
    }
    Ok(line)
}

/// Check a run of lines: each decodes to itself, seq rises by 1, and `prev` is the SHA-256 of the
/// previous line's bytes (64 zeros for seq 1).
pub fn verify_chain(lines: &[(Vec<u8>, Line)]) -> Result<(), JournalError> {
    let mut previous: Option<(&[u8], u64)> = None;
    for (bytes, line) in lines {
        match decode_line(bytes) {
            Ok(decoded) if decoded == *line => {}
            _ => return Err(JournalError::ChainBroken { seq: line.seq }),
        }
        match previous {
            None if line.seq == 1 && line.prev != ZERO_PREV => return Err(JournalError::ChainBroken { seq: 1 }),
            None => {}
            Some((prev_bytes, prev_seq)) => {
                if line.seq != prev_seq + 1 || line.prev != line_sha256(prev_bytes) {
                    return Err(JournalError::ChainBroken { seq: line.seq });
                }
            }
        }
        previous = Some((bytes, line.seq));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{hidden, note};
    use serde_json::json;

    fn chain(n: u64) -> Vec<(Vec<u8>, Line)> {
        let mut prev = ZERO_PREV.to_string();
        (1..=n)
            .map(|seq| {
                let bytes = encode_line(seq, &prev, &note("a", seq, &format!("text {seq}"))).unwrap();
                prev = line_sha256(&bytes);
                let line = decode_line(&bytes).unwrap();
                (bytes, line)
            })
            .collect()
    }

    #[test]
    fn wp0359_line_is_jcs_plus_newline() {
        let draft = hidden("item1", 2, true);
        let bytes = encode_line(7, ZERO_PREV, &draft).unwrap();
        assert_eq!(*bytes.last().unwrap(), b'\n');
        assert_eq!(bytes.iter().filter(|b| **b == b'\n').count(), 1);
        let body = &bytes[..bytes.len() - 1];
        assert_eq!(jcs_from_slice(body, MAX_LINE_BYTES).unwrap(), body);
        let expected = format!(
            concat!(
                r#"{{"actor":"operator","actor_verified":true,"after":true,"at_ms":1764000000000,"field":"hidden_everywhere","#,
                r#""key":{{"hash":null,"item_id":"item1","media_id":null,"media_path":null,"service":null}},"kind":"item.hidden_everywhere","#,
                r#""op_id":"{op}","prev":"{zero}","rev":2,"save_id":"{save}","seq":7,"v":1}}"#
            ),
            op = crate::test_support::OP,
            zero = ZERO_PREV,
            save = crate::test_support::SAVE
        );
        assert_eq!(std::str::from_utf8(body).unwrap(), expected);
        let line = decode_line(&bytes).unwrap();
        assert_eq!(line.seq, 7);
        assert_eq!(line.kind, voxvulgi_kernel::EntryKind::ItemHidden);
        assert_eq!(line.after, json!(true));
        let mut no_op = note("item1", 1, "x");
        no_op.op_id = None;
        assert!(std::str::from_utf8(&encode_line(1, ZERO_PREV, &no_op).unwrap()).unwrap().contains(r#""op_id":null"#));
    }

    #[test]
    fn wp0359_decode_refuses_noncanonical_duplicate_oversized_large_integer() {
        let bytes = encode_line(1, ZERO_PREV, &note("a", 1, "x")).unwrap();
        let text = std::str::from_utf8(&bytes[..bytes.len() - 1]).unwrap().to_owned();
        // spacing and key order
        let spaced = text.replacen(":", ": ", 1);
        assert!(matches!(decode_line(spaced.as_bytes()), Err(JournalError::Corrupt { .. })));
        let reordered = text.replacen(r#"{"actor":"operator","#, "{", 1).replacen(r#""v":1}"#, r#""v":1,"actor":"operator"}"#, 1);
        assert!(matches!(decode_line(reordered.as_bytes()), Err(JournalError::Corrupt { .. })));
        // number form 1.0 is not canonical
        assert!(matches!(decode_line(text.replace(r#""rev":1,"#, r#""rev":1.0,"#).as_bytes()), Err(JournalError::Corrupt { .. })));
        // duplicate key
        let duplicate = text.replacen(r#""field":"text","#, r#""field":"text","field":"text","#, 1);
        assert!(matches!(decode_line(duplicate.as_bytes()), Err(JournalError::Corrupt { .. })));
        // unknown field
        let unknown = text.replacen(r#""v":1}"#, r#""v":1,"w":2}"#, 1);
        assert!(matches!(decode_line(unknown.as_bytes()), Err(JournalError::Corrupt { .. })));
        // oversized
        let big = encode_line(1, ZERO_PREV, &note("a", 1, &"x".repeat(MAX_LINE_BYTES)));
        assert!(matches!(big, Err(JournalError::TooLarge { .. })));
        assert!(matches!(decode_line(&vec![b' '; MAX_LINE_BYTES + 1]), Err(JournalError::TooLarge { .. })));
        // integers above 2^53 - 1, on read and on write
        let large = text.replacen(r#""rev":1,"#, r#""rev":9007199254740992,"#, 1);
        assert!(matches!(decode_line(large.as_bytes()), Err(JournalError::IntegerTooLarge)));
        let at_limit = text.replacen(r#""rev":1,"#, r#""rev":9007199254740991,"#, 1);
        assert_eq!(decode_line(at_limit.as_bytes()).unwrap().rev, 9_007_199_254_740_991);
        assert!(matches!(encode_line(1, ZERO_PREV, &note("a", 9_007_199_254_740_992, "x")), Err(JournalError::IntegerTooLarge)));
        let mut nested = note("a", 1, "x");
        nested.after = json!({"n": [1, -9_007_199_254_740_992i64]});
        assert!(matches!(encode_line(1, ZERO_PREV, &nested), Err(JournalError::IntegerTooLarge)));
        assert!(matches!(encode_line(9_007_199_254_740_992, ZERO_PREV, &note("a", 1, "x")), Err(JournalError::IntegerTooLarge)));
        // bad prev, seq 0
        assert!(encode_line(1, "ABC", &note("a", 1, "x")).is_err());
        assert!(encode_line(0, ZERO_PREV, &note("a", 1, "x")).is_err());
    }

    #[test]
    fn wp0364_encode_canonical() {
        let value = json!({"b": [1, 2.5, "x"], "a": {"z": null, "y": true}, "n": 9_007_199_254_740_991u64});
        let bytes = encode_canonical(&value).unwrap();
        assert_eq!(std::str::from_utf8(&bytes).unwrap(), r#"{"a":{"y":true,"z":null},"b":[1,2.5,"x"],"n":9007199254740991}"#);
        assert_eq!(jcs_from_slice(&bytes, 1 << 20).unwrap(), bytes, "its own canonical form");
        assert!(matches!(encode_canonical(&json!({"n": 9_007_199_254_740_992u64})), Err(JournalError::IntegerTooLarge)));
        assert!(matches!(encode_canonical(&json!([-9_007_199_254_740_992i64])), Err(JournalError::IntegerTooLarge)));
    }

    #[test]
    fn wp0359_chain_detects_change_gap_swap() {
        let lines = chain(5);
        verify_chain(&lines).unwrap();
        verify_chain(&lines[2..]).unwrap();
        // a changed byte inside line 3 (text 3 -> text 9)
        let mut changed = lines.clone();
        let text = String::from_utf8(changed[2].0.clone()).unwrap().replace("text 3", "text 9");
        changed[2].0 = text.into_bytes();
        assert!(matches!(verify_chain(&changed), Err(JournalError::ChainBroken { seq: 3 })));
        // the changed line re-decoded keeps its seq, but line 4's prev no longer matches
        let line = decode_line(&changed[2].0).unwrap();
        changed[2].1 = line;
        assert!(matches!(verify_chain(&changed), Err(JournalError::ChainBroken { seq: 4 })));
        // a gap
        let mut gap = lines.clone();
        gap.remove(2);
        assert!(matches!(verify_chain(&gap), Err(JournalError::ChainBroken { seq: 4 })));
        // a swap
        let mut swapped = lines.clone();
        swapped.swap(1, 2);
        assert!(matches!(verify_chain(&swapped), Err(JournalError::ChainBroken { .. })));
        // seq 1 must chain from 64 zeros
        let wrong_first = encode_line(1, &"1".repeat(64), &note("a", 1, "x")).unwrap();
        let line = decode_line(&wrong_first).unwrap();
        assert!(matches!(verify_chain(&[(wrong_first, line)]), Err(JournalError::ChainBroken { seq: 1 })));
    }
}
