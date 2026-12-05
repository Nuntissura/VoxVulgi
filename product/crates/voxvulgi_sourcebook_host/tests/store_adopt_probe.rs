//! WP-0365 MT-04 round-trip probe (A14; VV-0365-TD-019, TD-022): every risky shape of decision
//! claims and the roster's `x:@<handle>` profile link written and read back over `/rpc` on the
//! pinned server through the store port the product uses (`SurrealTrial`), with `type::of` of each
//! stored value. Four ways of sending text: a plain parameter string (the typed-strings class, board
//! stub WP-0372), a plain field of a CONTENT object, the `~` guard stored through
//! `string::slice($v, 1)` (the batch's free text), and inside one JSON text that starts with `[`
//! (claims_json). The answers go to `WP0365_PROBE_OUT` when it is set (wp_runs/WP-0365/mt04/).

mod store_harness;

use serde_json::{json, Value};
use store_harness::Rig;

const UUID: &str = "11111111-1111-4111-8111-111111111111";
const HEX32: &str = "0123456789abcdef0123456789abcdef";
const HEX64: &str = "8f14e45fceea167a5a36dedd4bea2543c0a1b2c3d4e5f60718293a4b5c6d7e8f";

fn shapes() -> Vec<&'static str> {
    vec![
        "2004-02-29", "2026-08-15T08:46:44Z", "a:b", "x:@summer", UUID, r"D:\x", r"D:\\x", "250426", "", HEX64, HEX32,
        "2025-09-23", "2026-05-24T16:30:21Z", "x:@summer_fan_01", "sb_item:abc", "evt_260404_music_core", "Sat 4 Apr 2026 · 37 …",
    ]
}

const PROBE_SQL: &str = "\
RETURN $shapes.map(|$x| type::of($x));
FOR $row IN $rows {
    UPSERT type::record('wp0365_probe', $row.i) CONTENT {
        plain: $row.plain, guarded: string::slice($row.guarded, 1), lanes: $row.lanes, claim_day: $row.day, size: $row.size
    } RETURN NONE;
};
UPSERT type::record('wp0365_probe', 'claims') CONTENT { claims_json: $claims, item_id: $uuid } RETURN NONE;
UPSERT type::record('wp0365_probe', $hex64) CONTENT { key_form: 'hex64' } RETURN NONE;
UPSERT type::record('wp0365_probe', $hex32) CONTENT { key_form: 'hex32' } RETURN NONE;
SELECT record::id(id) AS k, plain, type::of(plain) AS plain_type, guarded, type::of(guarded) AS guarded_type,
    type::of(lanes) AS lanes_type, type::of(claim_day) AS day_type, type::of(size) AS size_type
    FROM wp0365_probe WHERE type::is_int(record::id(id)) ORDER BY k;
SELECT claims_json, type::of(claims_json) AS claims_type, type::of(item_id) AS item_type, <string>item_id AS item_text
    FROM type::record('wp0365_probe', 'claims');
SELECT key_form, type::of(record::id(id)) AS key_type, <string>record::id(id) AS key_text FROM wp0365_probe WHERE key_form != NONE ORDER BY key_form;";

#[test]
fn wp0365_round_trip_probe_of_risky_shapes() {
    let rig = Rig::memory("wp0365_probe");
    let shapes = shapes();
    // Each row as the planners send one: an object parameter with the value plain and guarded.
    let rows: Vec<Value> = shapes.iter().enumerate()
        .map(|(i, s)| json!({"i": i, "plain": s, "guarded": format!("~{s}"), "lanes": ["kept", "rejects"], "day": 20_260_404, "size": 12_345}))
        .collect();
    let claims_rows: Vec<Value> = shapes.iter().enumerate().map(|(i, s)| json!({"ledger": "media_items", "line": i + 1, "event_date": s})).collect();
    let claims = serde_json::to_string(&claims_rows).unwrap();
    let params = json!({"shapes": shapes, "rows": rows, "claims": claims, "uuid": UUID, "hex64": HEX64, "hex32": HEX32});
    let answers = rig.write(PROBE_SQL, params.clone());
    if let Some(out) = std::env::var_os("WP0365_PROBE_OUT") {
        let record = json!({"sql": PROBE_SQL, "params": params, "answers": answers});
        std::fs::write(&out, serde_json::to_string_pretty(&record).unwrap()).unwrap();
    }
    let received: Vec<String> = serde_json::from_value(answers[0].clone()).unwrap();
    let rows = answers[answers.len() - 3].as_array().unwrap();
    assert_eq!(rows.len(), shapes.len());
    let mut plain_typed = Vec::new();
    for (i, shape) in shapes.iter().enumerate() {
        let row = &rows[i];
        // The guard: every shape stays text, equal after reading.
        assert_eq!((row["guarded"].as_str(), row["guarded_type"].as_str()), (Some(*shape), Some("string")), "guarded {shape:?}");
        // Fixed words, integers and arrays keep their types.
        assert_eq!((row["lanes_type"].as_str(), row["day_type"].as_str(), row["size_type"].as_str()), (Some("array"), Some("int"), Some("int")));
        if row["plain_type"] != "string" {
            plain_typed.push((shape.to_string(), row["plain_type"].clone(), row["plain"].clone(), received[i].clone()));
        }
    }
    // The roster's profile link stays text as a plain parameter (the '@' keeps it off word:word).
    for link in ["x:@summer", "x:@summer_fan_01"] {
        let i = shapes.iter().position(|s| *s == link).unwrap();
        assert_eq!((rows[i]["plain"].as_str(), rows[i]["plain_type"].as_str()), (Some(link), Some("string")), "{link}");
    }
    // The typed-strings class (WP-0372) is still there for plain strings: a date, a datetime,
    // word:word and a uuid come back typed, so this packet sends no free text as a plain string.
    for typed in ["2004-02-29", "2026-08-15T08:46:44Z", "a:b", UUID] {
        assert!(plain_typed.iter().any(|(s, ..)| s == typed), "{typed} expected typed as a plain string: {plain_typed:?}");
    }
    // claims_json: one text starting with '[' holding every shape, equal after reading.
    let claim = &answers[answers.len() - 2][0];
    assert_eq!((claim["claims_json"].as_str(), claim["claims_type"].as_str()), (Some(claims.as_str()), Some("string")));
    // A uuid-shaped item id arrives as a uuid; its string form is the lowercase hyphenated text.
    assert_eq!((claim["item_type"].as_str(), claim["item_text"].as_str()), (Some("uuid"), Some(UUID)));
    // 64-hex record keys stay text keys; 32 hex is the uuid-shaped key the contract avoids.
    let keys = answers[answers.len() - 1].as_array().unwrap();
    let hex64 = keys.iter().find(|k| k["key_form"] == "hex64").unwrap();
    assert_eq!((hex64["key_type"].as_str(), hex64["key_text"].as_str()), (Some("string"), Some(HEX64)));
    eprintln!("plain strings stored typed: {plain_typed:?}");
    eprintln!("32-hex key: {}", keys.iter().find(|k| k["key_form"] == "hex32").unwrap());
}
