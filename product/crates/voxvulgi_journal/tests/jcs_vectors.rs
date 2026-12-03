//! RFC 8785 vectors through the journal's own encoder and decoder (A05): UTF-16 key order,
//! number forms (Appendix B) and string escapes, under this build's resolved serde_json features.

use serde_json::{json, Map, Value};
use voxvulgi_journal::{decode_line, encode_line, JournalError, ZERO_PREV};
use voxvulgi_kernel::{EntryDraft, EntryKind};

fn draft(key: Map<String, Value>, after: Value) -> EntryDraft {
    EntryDraft {
        kind: EntryKind::NoteText,
        key,
        field: "text".into(),
        rev: 1,
        after,
        save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(),
        op_id: None,
        actor: "operator".into(),
        actor_verified: true,
        at_ms: 0,
    }
}

fn line_text(d: &EntryDraft) -> String {
    let bytes = encode_line(1, ZERO_PREV, d).unwrap();
    decode_line(&bytes).unwrap();
    String::from_utf8(bytes).unwrap()
}

/// RFC 8785 Appendix B: IEEE 754 bits and their canonical text.
const NUMBERS: [(u64, &str); 22] = [
    (0x0000000000000000, "0"),
    (0x8000000000000000, "0"),
    (0x0000000000000001, "5e-324"),
    (0x8000000000000001, "-5e-324"),
    (0x7fefffffffffffff, "1.7976931348623157e+308"),
    (0xffefffffffffffff, "-1.7976931348623157e+308"),
    (0x4430000000000000, "295147905179352830000"),
    (0x44b52d02c7e14af5, "9.999999999999997e+22"),
    (0x44b52d02c7e14af6, "1e+23"),
    (0x44b52d02c7e14af7, "1.0000000000000001e+23"),
    (0x444b1ae4d6e2ef4e, "999999999999999700000"),
    (0x444b1ae4d6e2ef4f, "999999999999999900000"),
    (0x444b1ae4d6e2ef50, "1e+21"),
    (0x3eb0c6f7a0b5ed8c, "9.999999999999997e-7"),
    (0x3eb0c6f7a0b5ed8d, "0.000001"),
    (0x41b3de4355555553, "333333333.3333332"),
    (0x41b3de4355555554, "333333333.33333325"),
    (0x41b3de4355555555, "333333333.3333333"),
    (0x41b3de4355555556, "333333333.3333334"),
    (0x41b3de4355555557, "333333333.33333343"),
    (0xbecbf647612f3696, "-0.0000033333333333333333"),
    (0x43143ff3c1cb0959, "1424953923781206.2"),
];

#[test]
fn wp0359_rfc8785_appendix_b_number_forms() {
    let mut failures = Vec::new();
    for (bits, expected) in NUMBERS {
        let value = serde_json::Number::from_f64(f64::from_bits(bits)).map(Value::Number).unwrap();
        let text = line_text(&draft(Map::new(), value));
        if !text.contains(&format!("\"after\":{expected},")) {
            failures.push(format!("{bits:016x}: expected {expected} in {text}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn wp0359_rfc8785_integers_above_two_pow_53_are_refused() {
    // Appendix B lists 2^53 as "9007199254740992": exact on paper, but above the journal's bound.
    for bits in [0x4340000000000000u64, 0xc340000000000000] {
        let value = serde_json::Number::from_f64(f64::from_bits(bits)).map(Value::Number).unwrap();
        assert!(matches!(encode_line(1, ZERO_PREV, &draft(Map::new(), value)), Err(JournalError::IntegerTooLarge)));
    }
}

#[test]
fn wp0359_rfc8785_utf16_key_order() {
    let mut key = Map::new();
    // U+FB33 written as an escape: editors may store the decomposed U+05D3 U+05BC instead.
    for k in ["\u{20AC}", "\r", "\u{FB33}", "1", "\u{1F600}", "\u{0080}", "\u{00F6}"] {
        key.insert(k.into(), json!(1));
    }
    let text = line_text(&draft(key, Value::Null));
    let expected = "\"key\":{\"\\r\":1,\"1\":1,\"\u{0080}\":1,\"\u{00F6}\":1,\"\u{20AC}\":1,\"\u{1F600}\":1,\"\u{FB33}\":1}";
    assert!(text.contains(expected), "{text}");
}

#[test]
fn wp0359_rfc8785_section_3_2_2_example() {
    let after = json!({
        "numbers": [333333333.33333329, 1E30, 4.50, 2e-3, 0.000000000000000000000000001],
        "string": "\u{20ac}$\u{000F}\nA'B\"\\\\\"/",
        "literals": [null, true, false]
    });
    let text = line_text(&draft(Map::new(), after));
    let expected = r#""after":{"literals":[null,true,false],"numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27],"string":"€$\u000f\nA'B\"\\\\\"/"}"#;
    assert!(text.contains(expected), "{text}");
}

#[test]
fn wp0359_rfc8785_non_canonical_input_is_refused() {
    let canonical = line_text(&draft(Map::new(), json!(4.5)));
    assert!(decode_line(canonical.as_bytes()).is_ok());
    let spelled = canonical.replace("\"after\":4.5", "\"after\":4.50");
    assert!(matches!(decode_line(spelled.as_bytes()), Err(JournalError::Corrupt { .. })));
    let escaped = canonical.replace("\"operator\"", "\"\\u006fperator\"");
    assert!(matches!(decode_line(escaped.as_bytes()), Err(JournalError::Corrupt { .. })));
}
