//! WP-0362 unit checks moved from `src` (remediation pass of decision mt06-defects, keeping
//! voxvulgi_calendar's src within its 4,000-line budget): base64, the commit statement's shape and
//! guard, and the additive schema.

use serde_json::json;
use voxvulgi_annotations::PlanOutcome;
use voxvulgi_calendar::attach::{decode_base64, encode_base64};
use voxvulgi_calendar::plans::{calendar_plan, guard, CalRow, CALENDAR_COMMIT_SQL, TABLES};
use voxvulgi_calendar::CALENDAR_SCHEMA;

#[test]
fn wp0362_base64_round_trip() {
    for (raw, text) in [(&b""[..], ""), (b"f", "Zg=="), (b"fo", "Zm8="), (b"foo", "Zm9v"), (b"foob", "Zm9vYg=="), (b"\xff\x00\x80", "/wCA")] {
        assert_eq!(encode_base64(raw), text);
        assert_eq!(decode_base64(text).unwrap(), raw);
    }
    let all: Vec<u8> = (0..=255).collect();
    assert_eq!(decode_base64(&encode_base64(&all)).unwrap(), all);
    for bad in ["Z", "Zm9v!", "Zh==", "Zm9vY", "Zm9v\u{e9}"] {
        assert!(decode_base64(bad).is_err(), "{bad}");
    }
}

#[test]
fn wp0362_commit_sql_shape_and_guard() {
    assert!(CALENDAR_COMMIT_SQL.starts_with("LET $current = $rows.map("));
    assert!(CALENDAR_COMMIT_SQL.ends_with("RETURN $current;"));
    for t in TABLES.iter().filter(|t| **t != "sb_event_subject" && **t != "sb_placement") {
        assert!(CALENDAR_COMMIT_SQL.contains(&format!("$r.table == '{t}'")), "{t}");
    }
    assert_eq!(guard("2025-06-21"), "~2025-06-21");
    let plan = calendar_plan(Vec::new(), vec![
        CalRow { table: "sb_event", key: "a".into(), expected_rev: 2, fields: json!({"x": 1}), text: json!({}) },
        CalRow { table: "sb_event", key: "a".into(), expected_rev: 2, fields: json!({"y": 2}), text: json!({"name": "~n"}) },
    ], json!({})).unwrap();
    let PlanOutcome::Planned(plan) = plan else { panic!("planned") };
    assert_eq!(plan.expected, vec![("a".to_owned(), 2)]);
    assert_eq!(plan.params["rows"][0]["fields"], json!({"x": 1, "y": 2}));
}

#[test]
fn wp0362_calendar_schema_is_additive() {
    assert_eq!(CALENDAR_SCHEMA.len(), 15);
    for statement in CALENDAR_SCHEMA {
        assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
    }
}
